// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 按章导出限幅前的独立音轨。人声按计划逐句路由，未占用区间用稀疏文件补零。
use super::{Sounds, invalid, issue_text};
use crate::{
    AudioError, CancelToken, Project,
    assemble::{bus_analysis, cached_analysis, load_chapter, plan_segments},
};
use aw_dsp::{PROJECT_RATE, PreMasterStream};
use std::{
    collections::{BTreeSet, HashMap},
    fs::{self, File, OpenOptions},
    io::{Seek, SeekFrom, Write},
    path::Path,
    sync::Arc,
};

#[derive(uniffi::Record)]
pub struct StemExport {
    pub frames: u64,
    pub files: Vec<String>,
}

fn wave(path: &Path, frames: u64) -> std::io::Result<()> {
    let mut file = File::create_new(path)?;
    let size = (frames * 8) as u32;
    file.write_all(b"RIFF")?;
    file.write_all(&(size + 36).to_le_bytes())?;
    file.write_all(b"WAVEfmt ")?;
    file.write_all(&16u32.to_le_bytes())?;
    file.write_all(&3u16.to_le_bytes())?;
    file.write_all(&2u16.to_le_bytes())?;
    file.write_all(&PROJECT_RATE.to_le_bytes())?;
    file.write_all(&(PROJECT_RATE * 8).to_le_bytes())?;
    file.write_all(&8u16.to_le_bytes())?;
    file.write_all(&32u16.to_le_bytes())?;
    file.write_all(b"data")?;
    file.write_all(&size.to_le_bytes())?;
    file.set_len(44 + u64::from(size))
}

fn put(dir: &Path, name: &str, at: u64, samples: impl Iterator<Item = f32>) -> std::io::Result<()> {
    let bytes: Vec<_> = samples.flat_map(f32::to_le_bytes).collect();
    let mut file = OpenOptions::new().write(true).open(dir.join(name))?;
    file.seek(SeekFrom::Start(44 + 8 * at))?;
    file.write_all(&bytes)
}
fn fail(e: std::io::Error) -> AudioError {
    invalid(format!("写入分轨失败：{e}"))
}

#[uniffi::export]
impl Project {
    /// 有音轨放不进来时先报错列出；用户同意后带 `accept_mix_issues` 重试，缺的写进清单的 warnings。
    #[uniffi::method(default(accept_mix_issues = false))]
    pub fn export_stems(
        &self,
        chapter_id: i64,
        destination: String,
        cancel: Arc<CancelToken>,
        accept_mix_issues: bool,
    ) -> Result<StemExport, AudioError> {
        let dest = Path::new(&destination);
        if !dest.is_absolute() || dest.try_exists().map_err(fail)? {
            return Err(invalid("请选择尚不存在的分轨目录"));
        }
        let stop = || cancel.is_cancelled();
        let (input, names) = {
            let guard = self.lock()?;
            let names = guard
                .characters()?
                .into_iter()
                .map(|c| (c.id, c.name))
                .collect::<HashMap<_, _>>();
            (load_chapter(&guard, chapter_id)?, names)
        };
        if input.first_unready.is_some() {
            return Err(invalid("请先生成本章全部人声"));
        }
        let mut p = plan_segments(
            &input.segments,
            true,
            Some(PROJECT_RATE),
            &mut |seg, src, rate| {
                if stop() {
                    return Err(aw_dsp::DspError::Cancelled);
                }
                bus_analysis(seg, src, rate, &mut cached_analysis)
            },
        )?;
        input
            .mix
            .attach(&mut p, &input.segments, None, Sounds::Delivery, &stop)?;
        let issues = p.mix.as_ref().map(|b| b.issues()).unwrap_or_default();
        if !issues.is_empty() && !accept_mix_issues {
            return Err(invalid(issue_text(&issues)));
        }
        let frames = p.plan.total_frames;
        if frames > (u64::from(u32::MAX) - 36) / 8 {
            return Err(invalid("本章分轨超过 WAV 4 GiB 上限，请先拆章"));
        }
        let mut tracks = BTreeSet::from([
            "music.wav".to_owned(),
            "ambience.wav".to_owned(),
            "sfx.wav".to_owned(),
            "narration.wav".to_owned(),
        ]);
        let mut roles = HashMap::new();
        let mut labels = std::collections::BTreeMap::new();
        for item in &p.plan.items {
            let voice = item.track.as_ref().and_then(|t| t.character_id);
            let name = voice.map_or_else(|| "narration.wav".into(), |id| format!("role-{id}.wav"));
            let label = voice
                .and_then(|id| names.get(&id).cloned())
                .unwrap_or_else(|| "旁白".into());
            labels.insert(name.clone(), label);
            tracks.insert(name.clone());
            roles.insert(p.segments[item.segment_index].id, name);
        }
        let files = tracks.into_iter().collect::<Vec<_>>();
        let dir = tempfile::Builder::new()
            .prefix(".aw-stems-")
            .tempdir_in(dest.parent().ok_or_else(|| invalid("请选择上级目录"))?)
            .map_err(fail)?;
        let root = dir.path();
        for file in &files {
            wave(&root.join(file), frames).map_err(fail)?;
        }
        let mut stream = PreMasterStream::new(&p.plan, &p.segments);
        let mut at = 0;
        let mut cursor = 0;
        while let Some(mono) = stream.next_block(32768)? {
            if stop() {
                return Err(invalid("已取消分轨导出"));
            }
            let end = at + mono.len() as u64;
            while let Some(line) = p.plan.timeline.get(cursor) {
                if line.start_frame >= end {
                    break;
                }
                if let Some(file) = roles.get(&line.segment_id) {
                    let start = line.start_frame.max(at);
                    let slice =
                        &mono[(start - at) as usize..(line.end_frame.min(end) - at) as usize];
                    put(root, file, start, slice.iter().flat_map(|&v| [v, v])).map_err(fail)?;
                }
                if line.end_frame > end {
                    break;
                }
                cursor += 1;
            }
            if let Some(bus) = &p.mix {
                for kind in ["music", "ambience", "sfx"] {
                    let mut block = vec![0.; mono.len() * 2];
                    bus.add(at, &mut block, Some(kind))?;
                    if block.iter().any(|x| *x != 0.) {
                        put(root, &format!("{kind}.wav"), at, block.into_iter()).map_err(fail)?;
                    }
                }
            }
            at = end;
        }
        if stop() || at != frames {
            return Err(invalid("分轨导出中断"));
        }
        let meta = serde_json::json!({"sample_rate":PROJECT_RATE,"channels":2,"frames":frames,"files":files,"roles":labels,
          "processing":"统一零点，32 位浮点。含句级增益、淡化和闪避，位于整章母带增益与限幅之前。",
          "dialogue":"逐句独立路由","inseparable_overlaps":[],"warnings":issues.iter().map(|i| &i.message).collect::<Vec<_>>()});
        fs::write(root.join("manifest.json"), meta.to_string()).map_err(fail)?;
        if dest.try_exists().map_err(fail)? {
            return Err(invalid("分轨目录已经存在"));
        }
        fs::rename(root, dest).map_err(fail)?;
        Ok(StemExport { frames, files })
    }
}
