// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 工程帧定位，所有包络和循环相位只依赖绝对帧号。随机跳转不需要重放前一段。
use super::{
    MixIssue, MixIssueKind, MixPlan, MixSettings, Planned, Sounds, frames,
    place::{End, Lines, Spot},
    source::Source,
};
use aw_dsp::{DspError, PROJECT_RATE, power_db};
use aw_project::AssemblySegment;
use std::{
    collections::{HashMap, VecDeque},
    hash::{DefaultHasher, Hash, Hasher},
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
};

const HOP: u64 = 480; // 10 ms
/// 还看不到终点的事件用的终点，远大于任何章长，淡出因此不会触发。
const OPEN: u64 = 1 << 52;

fn voice_key(p: &Planned) -> u64 {
    let mut key = DefaultHasher::new();
    p.plan.total_frames.hash(&mut key);
    for x in &p.plan.items {
        x.audio.source_fingerprint.hash(&mut key);
        x.audio.trim.hash(&mut key);
        x.audio.gain_db.to_bits().hash(&mut key);
        x.lead_silence.hash(&mut key);
        x.audio_len.hash(&mut key);
    }
    key.finish()
}

/// 每 10 ms 的人声活动度（0～1）。由句级分析时记下的功率摆到章内位置，不解码音频，
/// 所以边渲染边播放时开销不随前缀变长，前缀与整章在同一位置的值也相同。
fn activity(p: &Planned) -> Vec<f32> {
    let mut power = vec![0f32; p.plan.total_frames.div_ceil(HOP) as usize];
    let mut cursor = 0u64;
    for item in &p.plan.items {
        cursor += item.lead_silence;
        let end = cursor + item.audio_len;
        for (i, &level) in item.audio.power.iter().enumerate() {
            let from = cursor + i as u64 * HOP;
            let to = (from + HOP).min(end);
            if from >= to {
                break;
            }
            let value = 10f32.powf((power_db(level) + item.audio.gain_db as f32) / 10.);
            let hop = from / HOP;
            let split = to.min((hop + 1) * HOP);
            power[hop as usize] += value * (split - from) as f32 / HOP as f32;
            if to > split {
                power[hop as usize + 1] += value * (to - split) as f32 / HOP as f32;
            }
        }
        cursor = end;
    }
    power
        .into_iter()
        .map(|x| ((10. * x.max(1e-10).log10() + 54.) / 18.).clamp(0., 1.))
        .collect()
}

#[derive(Hash, Eq, PartialEq, Clone, Copy)]
struct Timing {
    attack: u32,
    release: u32,
    hold: u32,
    look: u32,
}
impl Timing {
    /// 人声结束后继续算到完全释放，越过章尾的自由尾音才不会突然跳回原音量。
    fn envelope(self, activity: &[f32]) -> Vec<f32> {
        let mut out = Vec::with_capacity(activity.len() + 1);
        let mut level = 0f32;
        let attack = 10. / self.attack.max(10) as f32;
        let release = 1. - (-30. / self.release.max(1) as f32).exp();
        let mut hold = 0;
        for i in 0.. {
            if i > activity.len() && level < 1e-4 {
                break;
            }
            let future = activity
                .get(i + (self.look / 10) as usize)
                .copied()
                .unwrap_or(0.);
            let target = future.max(activity.get(i).copied().unwrap_or(0.));
            if target > 0.1 {
                hold = self.hold.div_ceil(10);
            }
            if target >= level {
                level = (level + attack).min(target);
            } else if hold > 0 {
                hold -= 1;
            } else {
                level += (target - level) * release;
            }
            out.push(level);
        }
        out
    }
}

#[derive(Debug)]
struct Event {
    signature: u64,
    source: Arc<Source>,
    start: i64,
    end: u64,
    tail: Option<Tail>,
    /// 结尾淡出的帧数。
    fade_out: u64,
    settings: MixSettings,
    envelope: Arc<Vec<f32>>,
    /// 试听途中素材读不出，之后静音，并把 `lost` 列进问题清单。
    dead: AtomicBool,
    lost: MixIssue,
}

#[derive(Debug)]
pub(crate) struct MixBus {
    events: Vec<Event>,
    positions: Vec<super::MixPosition>,
    issues: Vec<MixIssue>,
    /// 试听时单轨读取失败只静音那一轨。
    lenient: bool,
}

/// 前缀变长后换总线：从接缝起 50 ms 内由旧总线过渡到新总线。两边相同时等于没有过渡，
/// 只有刚得知的终点淡出、长预读闪避等才会有差别，不让它突变。
pub(crate) struct Seam {
    pub bus: Arc<MixBus>,
    /// 接缝在新、旧计划里的帧位置。
    pub at: u64,
    pub old_at: u64,
}

const SEAM_FRAMES: u64 = frames(50);

impl Seam {
    /// 整块都在接缝过渡之后。
    pub(crate) fn passed(&self, start: u64) -> bool {
        start >= self.at + SEAM_FRAMES
    }
}

/// 循环的自然尾音最多在终点之后再留这么久。
const TAIL_MAX: u64 = frames(5000);
/// 不等一圈放完、直接转入尾段时的最短交叉。
const TAIL_CROSS: u64 = frames(50);

/// 循环的收尾。位置都从事件起点算起。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Tail {
    /// 从这里起放循环区后面的素材。
    at: u64,
    /// 与循环交叉多久。0 表示正好放完一圈，直接接上。
    cross: u64,
}

/// 事件的终点和收尾方式。
#[derive(Debug, PartialEq, Eq)]
struct Extent {
    end: u64,
    tail: Option<Tail>,
    fade_out: u64,
}

/// `limit` 为整章不含自由尾音的长度，前缀里没有。
///
/// 循环加自然尾音：终点后很快就能放完这一圈和尾段时，就完整放完。否则不等这一圈，
/// 从终点交叉到循环区后面的尾段，素材没有尾段就让循环继续；超过 `TAIL_MAX` 的部分淡出，
/// 不为一圈长循环把整章拉长。
fn extent(s: &MixSettings, start: i64, end: End, limit: Option<u64>) -> Extent {
    let len = s.frames as u64;
    let once = (start + s.frames).max(0) as u64;
    let plain = |end: u64| Extent {
        end: match limit {
            Some(limit) if !s.free_tail => end.min(limit),
            _ => end,
        },
        tail: None,
        fade_out: frames(s.fade_out_ms),
    };
    let end = match end {
        End::At(end) => end,
        End::Open => OPEN,
    };
    if !s.looping {
        return plain(if s.free_tail { once } else { end.min(once) });
    }
    if !s.free_tail || end == OPEN {
        return plain(end);
    }
    let region_end = if s.loop_end == 0 { len } else { s.loop_end };
    let region = region_end - s.loop_start;
    let cross = frames(s.crossfade_ms).min(region / 2);
    let period = region - cross;
    let stop = (end as i64 - start) as u64;
    // 终点之后第一处还没开始交叉的圈尾。
    let laps = (stop + cross).saturating_sub(region_end).div_ceil(period);
    let lap_end = region_end + laps * period;
    let release = len - region_end;
    let (tail, want) = if lap_end + release - stop <= TAIL_MAX || release == 0 {
        let tail = Tail {
            at: lap_end,
            cross: 0,
        };
        (tail, lap_end + release - stop)
    } else {
        let cross = cross.max(TAIL_CROSS).min(release).min(TAIL_MAX);
        (Tail { at: stop, cross }, release)
    };
    let extra = want.min(TAIL_MAX);
    Extent {
        end: end + extra,
        tail: Some(tail),
        fade_out: if want > extra {
            frames(s.fade_out_ms).max(extra)
        } else {
            frames(s.fade_out_ms)
        },
    }
}

impl MixBus {
    pub(super) fn positions(&self) -> Vec<super::MixPosition> {
        self.positions.clone()
    }

    /// 打开时就放不进来的音轨，加上试听途中素材读不出的。
    pub(crate) fn issues(&self) -> Vec<MixIssue> {
        let dead = self
            .events
            .iter()
            .filter(|e| e.dead.load(Ordering::Relaxed));
        let lost = dead.map(|e| e.lost.clone());
        self.issues.iter().cloned().chain(lost).collect()
    }

    pub(super) fn build(
        snapshot: &MixPlan,
        p: &mut Planned,
        used: &[AssemblySegment],
        horizon: Option<u32>,
        sounds: Sounds,
        stop: &dyn Fn() -> bool,
    ) -> Result<Self, DspError> {
        if p.sample_rate() != PROJECT_RATE {
            return Err(DspError::InvalidSampleRate(p.sample_rate()));
        }
        let mut bus = Self {
            events: Vec::new(),
            positions: Vec::new(),
            issues: Vec::new(),
            lenient: sounds == Sounds::Playback,
        };
        let lines = Lines::new(p, used, horizon);
        let mut sources = HashMap::<String, Option<Arc<Source>>>::new();
        let mut open = |s: &MixSettings| -> Result<Option<Arc<Source>>, DspError> {
            if let Some(f) = sources.get(&s.fingerprint) {
                return Ok(f.clone());
            }
            let f = match Source::open(&snapshot.root, s, stop) {
                Ok(f) => Some(Arc::new(f)),
                Err(DspError::Wav(_) | DspError::Io(_)) => None,
                Err(e) => return Err(e),
            };
            sources.insert(s.fingerprint.clone(), f.clone());
            Ok(f)
        };
        let mut curves = HashMap::<Timing, Arc<Vec<f32>>>::new();
        let mut speech = None;
        let mut total = p.plan.total_frames;
        let limit = p.complete.then_some(total);
        for clip in &snapshot.clips {
            if stop() {
                return Err(DspError::Cancelled);
            }
            let s = &clip.info.settings;
            if s.muted {
                continue;
            }
            let issue = |kind, why: String| MixIssue {
                chapter_id: snapshot.chapter,
                clip_id: clip.info.id,
                name: s.name.clone(),
                kind,
                message: format!("音轨「{}」{why}", s.name),
            };
            let missing = || {
                let why = "的素材缺失或内容不符，请在素材库重连，或静音该轨";
                issue(MixIssueKind::MissingSound, why.into())
            };
            let placed = match lines.place(clip) {
                // 人声还没生成到这里，位置未定，但素材缺不缺现在就能知道。
                Spot::Future => {
                    if sounds != Sounds::Layout && open(s)?.is_none() {
                        bus.issues.push(missing());
                    }
                    continue;
                }
                Spot::Nowhere(why) => Err(why),
                Spot::Placed { start, end } => {
                    let extent = extent(s, start, end, limit);
                    if extent.end > start.max(0) as u64 {
                        Ok((start, extent))
                    } else {
                        Err("按当前偏移落在本章音频之外")
                    }
                }
            };
            let (
                start,
                Extent {
                    end,
                    tail,
                    fade_out,
                },
            ) = match placed {
                Ok(x) => x,
                Err(why) => {
                    bus.issues.push(issue(MixIssueKind::NoPlace, why.into()));
                    continue;
                }
            };
            if p.complete {
                total = total.max(end);
            }
            bus.positions.push(super::MixPosition {
                id: clip.info.id,
                start_frame: start.max(0) as u64,
                end_frame: if p.complete { end } else { end.min(p.limit) },
            });
            if sounds == Sounds::Layout {
                continue;
            }
            let source = open(s)?;
            let Some(source) = source else {
                bus.issues.push(missing());
                continue;
            };
            let (envelope, voice) = if s.duck_db > 0. {
                let (voice, speech) = speech.get_or_insert_with(|| (voice_key(p), activity(p)));
                let t = Timing {
                    attack: s.attack_ms,
                    release: s.release_ms,
                    hold: s.hold_ms,
                    look: s.lookahead_ms,
                };
                let curve = curves
                    .entry(t)
                    .or_insert_with(|| Arc::new(t.envelope(speech)));
                (curve.clone(), *voice)
            } else {
                Default::default()
            };
            bus.events.push(Event {
                signature: event_signature(s, start, end, tail, voice)?,
                source,
                start,
                end,
                tail,
                fade_out,
                settings: s.clone(),
                envelope,
                dead: AtomicBool::new(false),
                lost: missing(),
            });
        }
        if total > p.plan.total_frames {
            let plan = Arc::make_mut(&mut p.plan);
            plan.tail_silence += total - plan.total_frames;
            plan.total_frames = total;
            plan.total_samples = total;
            p.limit = total;
        }
        bus.events.sort_by_key(|e| e.start);
        Ok(bus)
    }

    pub(crate) fn render(
        &self,
        start_frame: u64,
        mono: &[f32],
        seam: Option<&Seam>,
    ) -> Result<Vec<f32>, DspError> {
        let mut out: Vec<_> = mono.iter().flat_map(|&x| [x, x]).collect();
        match seam {
            Some(seam) if !seam.passed(start_frame) => {
                self.blend(start_frame, &mut out, seam)?;
            }
            _ => self.add(start_frame, &mut out, None)?,
        }
        Ok(out)
    }

    fn blend(&self, start: u64, out: &mut [f32], seam: &Seam) -> Result<(), DspError> {
        let mut new = vec![0.; out.len()];
        self.add(start, &mut new, None)?;
        let mut old = vec![0.; out.len()];
        // 接缝之前是已经播过的部分，按旧总线恢复限幅器状态。
        let shift = seam.old_at as i64 - seam.at as i64;
        let from = (start as i64 + shift).max(0) as u64;
        seam.bus.add(from, &mut old, None)?;
        for (i, x) in out.iter_mut().enumerate() {
            let frame = start + i as u64 / 2;
            let t = (frame.saturating_sub(seam.at) as f32 / SEAM_FRAMES as f32).min(1.);
            *x += old[i] + t * (new[i] - old[i]);
        }
        Ok(())
    }

    pub(super) fn add(
        &self,
        start: u64,
        out: &mut [f32],
        kind: Option<&str>,
    ) -> Result<(), DspError> {
        let end = start + out.len() as u64 / 2;
        for event in &self.events {
            if event.start >= end as i64 {
                break;
            }
            if event.end <= start
                || kind.is_some_and(|k| k != event.settings.kind)
                || event.dead.load(Ordering::Relaxed)
            {
                continue;
            }
            let first = start.max(event.start.max(0) as u64);
            let last = end.min(event.end);
            let part = &mut out[(first - start) as usize * 2..(last - start) as usize * 2];
            match event.cached_mix(first, part) {
                Err(DspError::Wav(_) | DspError::Io(_)) if self.lenient => {
                    event.dead.store(true, Ordering::Relaxed);
                }
                other => other?,
            }
        }
        Ok(())
    }
}

// 按事件单独缓存 4096 帧的立体声块。调配乐不逐出其他轨，不把母带增益烘进素材。
const CACHE_FRAMES: u64 = 4096;
const CACHE_BLOCKS: usize = 512; // 16 MiB
type BlockKey = (u64, u64);
#[derive(Default)]
struct Blocks {
    values: HashMap<BlockKey, Arc<[f32]>>,
    order: VecDeque<BlockKey>,
}
static BLOCKS: OnceLock<Mutex<Blocks>> = OnceLock::new();

fn event_signature(
    s: &MixSettings,
    start: i64,
    end: u64,
    tail: Option<Tail>,
    voice: u64,
) -> Result<u64, DspError> {
    let mut key = DefaultHasher::new();
    start.hash(&mut key);
    end.hash(&mut key);
    tail.hash(&mut key);
    if s.duck_db > 0. {
        voice.hash(&mut key);
    }
    serde_json::to_vec(s)
        .map_err(|e| DspError::Wav(e.to_string()))?
        .hash(&mut key);
    Ok(key.finish())
}

/// 把 `to` 线性交叉进 `pcm`。`done` 是已经走过的交叉帧数，共 `over` 帧。
fn crossfade(pcm: &mut [f32], to: &[f32], done: u64, over: u64) {
    for (j, (x, y)) in pcm.chunks_exact_mut(2).zip(to.chunks_exact(2)).enumerate() {
        let t = (done + j as u64) as f32 / over as f32;
        for c in 0..2 {
            x[c] += t * (y[c] - x[c]);
        }
    }
}

impl Event {
    fn cached_mix(&self, first: u64, out: &mut [f32]) -> Result<(), DspError> {
        let cache = BLOCKS.get_or_init(Default::default);
        let mut consumed = 0;
        self.source.verify()?;
        while consumed < out.len() {
            let frame = first + consumed as u64 / 2;
            let base = frame / CACHE_FRAMES * CACHE_FRAMES;
            let offset = ((frame - base) * 2) as usize;
            let key = (self.signature, base);
            let hit = cache.lock().ok().and_then(|c| c.values.get(&key).cloned());
            let block = if let Some(hit) = hit {
                hit
            } else {
                let mut samples = vec![0.; CACHE_FRAMES as usize * 2];
                let from = base.max(self.start.max(0) as u64);
                let to = (base + CACHE_FRAMES).min(self.end);
                self.mix(
                    from,
                    &mut samples[((from - base) * 2) as usize..((to - base) * 2) as usize],
                )?;
                let samples: Arc<[f32]> = samples.into();
                if let Ok(mut c) = cache.lock()
                    && !c.values.contains_key(&key)
                {
                    if c.order.len() >= CACHE_BLOCKS
                        && let Some(old) = c.order.pop_front()
                    {
                        c.values.remove(&old);
                    }
                    c.order.push_back(key);
                    c.values.insert(key, samples.clone());
                }
                samples
            };
            let n = (out.len() - consumed).min(block.len() - offset);
            for (dst, x) in out[consumed..consumed + n]
                .iter_mut()
                .zip(&block[offset..offset + n])
            {
                *dst += x;
            }
            consumed += n;
        }
        Ok(())
    }

    /// 不看尾段时从 `elapsed` 起的素材，最多 `n` 帧，到一圈的边界就停。
    fn body(&self, elapsed: u64, n: usize) -> Result<Vec<f32>, DspError> {
        let s = &self.settings;
        let limit = if s.looping && s.loop_end > 0 {
            s.loop_end
        } else {
            s.frames as u64
        };
        if !s.looping {
            return self.source.read(elapsed, n);
        }
        let width = limit - s.loop_start;
        let cross = frames(s.crossfade_ms).min(width / 2);
        let pos = if elapsed < limit {
            elapsed
        } else {
            s.loop_start + cross + (elapsed - limit) % (width - cross)
        };
        let n = n.min((limit - pos) as usize);
        let mut pcm = self.source.read(pos, n)?;
        // 最后一圈后面接自然尾音，不再淡入循环开头。
        let last_lap = self
            .tail
            .is_some_and(|t| t.cross == 0 && t.at == elapsed + limit - pos);
        if cross != 0 && !last_lap && pos + n as u64 > limit - cross {
            let from = pos.max(limit - cross);
            let extra = self.source.read(
                s.loop_start + from - (limit - cross),
                (pos + n as u64 - from) as usize,
            )?;
            let done = from - (limit - cross);
            crossfade(&mut pcm[(from - pos) as usize * 2..], &extra, done, cross);
        }
        Ok(pcm)
    }

    /// 从 `elapsed` 起的素材，含收尾，最多 `n` 帧。
    fn pcm(&self, elapsed: u64, n: usize) -> Result<Vec<f32>, DspError> {
        let Some(tail) = self.tail else {
            return self.body(elapsed, n);
        };
        if elapsed < tail.at {
            return self.body(elapsed, n.min((tail.at - elapsed) as usize));
        }
        let s = &self.settings;
        let region_end = if s.loop_end == 0 {
            s.frames as u64
        } else {
            s.loop_end
        };
        let done = elapsed - tail.at;
        if done >= tail.cross {
            return self.source.read(region_end + done, n);
        }
        let mut pcm = self.body(elapsed, n.min((tail.cross - done) as usize))?;
        let release = self.source.read(region_end + done, pcm.len() / 2)?;
        crossfade(&mut pcm, &release, done, tail.cross);
        Ok(pcm)
    }

    fn mix(&self, first: u64, out: &mut [f32]) -> Result<(), DspError> {
        let s = &self.settings;
        let gain = 10f32.powf(s.gain_db / 20.);
        let lr = [
            gain * (1. - s.pan.max(0.)).sqrt(),
            gain * (1. + s.pan.min(0.)).sqrt(),
        ];
        let mut cursor = 0;
        while cursor < out.len() / 2 {
            let at = first + cursor as u64;
            let elapsed = (at as i64 - self.start) as u64;
            let pcm = self.pcm(elapsed, out.len() / 2 - cursor)?;
            let n = pcm.len() / 2;
            for (j, pair) in pcm.chunks_exact(2).enumerate() {
                let f = at + j as u64;
                let fade = |dist: u64, over: u64| {
                    if over == 0 {
                        1.
                    } else {
                        (dist as f32 / over as f32).min(1.)
                    }
                };
                let mut g = fade(elapsed + j as u64, frames(s.fade_in_ms))
                    * fade(self.end - f - 1, self.fade_out);
                let idx = (f / HOP) as usize;
                if let Some(&v) = self.envelope.get(idx) {
                    let next = self.envelope.get(idx + 1).copied().unwrap_or(v);
                    let depth = v + (next - v) * (f % HOP) as f32 / HOP as f32;
                    g *= 10f32.powf(-s.duck_db * depth / 20.);
                }
                for c in 0..2 {
                    out[2 * (cursor + j) + c] += pair[c] * lr[c] * g;
                }
            }
            cursor += n;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ducking_holds_over_short_gaps_then_releases() {
        let mut activity = vec![1.; 12];
        activity.extend([0.; 14]);
        activity.extend([1.; 10]);
        activity.extend([0.; 90]);
        let envelope = Timing {
            attack: 80,
            release: 400,
            hold: 180,
            look: 80,
        }
        .envelope(&activity);
        assert!(envelope[0] < 0.2 && envelope[7] > 0.99);
        assert!(envelope[8..36].iter().all(|v| *v > 0.99));
        assert!(envelope[120] < 0.02);
    }

    #[test]
    fn clip_cache_depends_on_sound_timing_and_affected_voice_only() {
        let mut s = MixSettings::new("a".repeat(64), "雨".into(), "ambience".into(), 48000);
        let a = event_signature(&s, 100, 200, None, 1).unwrap();
        assert_eq!(a, event_signature(&s, 100, 200, None, 2).unwrap());
        assert_ne!(a, event_signature(&s, 100, 201, None, 1).unwrap());
        s.duck_db = 4.;
        let b = event_signature(&s, 100, 200, None, 1).unwrap();
        assert_ne!(a, b);
        assert_ne!(b, event_signature(&s, 100, 200, None, 2).unwrap());
        s.pan = 0.5;
        assert_ne!(b, event_signature(&s, 100, 200, None, 1).unwrap());
    }
}
