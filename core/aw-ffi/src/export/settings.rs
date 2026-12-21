// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 导出设置（按书保存）：响度预设、写进文件的元数据、封面来源、AAC 码率、输出采样率与声道。
//!
//! 存在 `book.settings_json` 的 `export` 键里；没保存过的字段用导入时的元数据兜底。
//! 自定义封面复制进项目包（`export-cover.jpg` / `.png`），不引用外部路径。

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::errors::ProjectError;
use crate::project::Project;

const SETTINGS_KEY: &str = "export";
const CUSTOM_COVER_STEM: &str = "export-cover";
/// 自定义封面在项目包里只可能是这两个文件名（设置里写别的名字一律不认）。
const CUSTOM_COVER_NAMES: [&str; 2] = ["export-cover.jpg", "export-cover.png"];
/// 自定义封面的大小上限。
const MAX_COVER_BYTES: u64 = 20 * 1024 * 1024;
const MAX_FIELD_CHARS: usize = 500;
const MAX_DESCRIPTION_CHARS: usize = 10_000;
/// 没保存过码率时用的值（与 ExportOptions 里 0 的含义一致）。
const DEFAULT_BITRATE_KBPS: u32 = 64;
/// 能保存的码率范围（kbps）。编码器在当前采样率下到底支持哪些，由界面按 AudioToolbox 查询结果过滤。
const BITRATE_RANGE_KBPS: std::ops::RangeInclusive<u32> = 8..=320;

/// 响度预设。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, uniffi::Enum)]
pub enum LoudnessPreset {
    /// -18 LUFS、峰值 -3 dBFS（默认）。
    #[default]
    Standard,
    /// ACX：RMS -23～-18 dB（目标 -20）、峰值 ≤ -3 dBFS；底噪超过 -60 dB 时给警告。
    Acx,
    /// 播客：-16 LUFS、真峰值 -1 dBTP。
    Podcast,
}

impl LoudnessPreset {
    pub(crate) fn dsp(self) -> aw_dsp::LoudnessPreset {
        match self {
            Self::Standard => aw_dsp::LoudnessPreset::Standard,
            Self::Acx => aw_dsp::LoudnessPreset::Acx,
            Self::Podcast => aw_dsp::LoudnessPreset::Podcast,
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Acx => "acx",
            Self::Podcast => "podcast",
        }
    }

    fn from_key(key: &str) -> Self {
        match key {
            "acx" => Self::Acx,
            "podcast" => Self::Podcast,
            _ => Self::Standard,
        }
    }
}

/// 输出采样率。章音频是 24 kHz：选 24 kHz 时不重采样（与 M1 逐位相同），
/// 选 44.1 / 48 kHz 时母带后用带限 sinc 重采样，再在输出采样率上限幅。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, uniffi::Enum)]
pub enum ExportSampleRate {
    #[default]
    Hz24000,
    Hz44100,
    Hz48000,
}

impl ExportSampleRate {
    pub fn hz(self) -> u32 {
        match self {
            Self::Hz24000 => 24_000,
            Self::Hz44100 => 44_100,
            Self::Hz48000 => 48_000,
        }
    }

    fn from_hz(hz: u64) -> Option<Self> {
        [Self::Hz24000, Self::Hz44100, Self::Hz48000]
            .into_iter()
            .find(|r| u64::from(r.hz()) == hz)
    }
}

/// 输出声道。立体声是左右相同的双单声道（声像定位留到 M5）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, uniffi::Enum)]
pub enum ExportChannels {
    #[default]
    Mono,
    Stereo,
}

impl ExportChannels {
    pub fn count(self) -> u32 {
        match self {
            Self::Mono => 1,
            Self::Stereo => 2,
        }
    }

    fn from_count(n: u64) -> Option<Self> {
        match n {
            1 => Some(Self::Mono),
            2 => Some(Self::Stereo),
            _ => None,
        }
    }
}

/// 写进 M4B 的元数据（空字符串表示不写；书名不能为空）。
#[derive(Debug, Clone, PartialEq, Eq, Default, uniffi::Record)]
pub struct ExportMetadata {
    pub title: String,
    pub author: String,
    pub narrator: String,
    pub year: String,
    pub genre: String,
    pub description: String,
}

/// 封面来源。
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ExportCoverChoice {
    /// 导入时的封面。
    Imported,
    /// 用 `set_export_cover_image` 设置的图片。
    Custom,
    /// 不嵌入封面。
    NoCover,
}

impl ExportCoverChoice {
    fn key(self) -> &'static str {
        match self {
            Self::Imported => "imported",
            Self::Custom => "custom",
            Self::NoCover => "none",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ExportSettings {
    pub loudness: LoudnessPreset,
    pub metadata: ExportMetadata,
    pub cover: ExportCoverChoice,
    /// AAC 码率（kbps），按书保存；没保存过时 64。
    pub bitrate_kbps: u32,
    /// 输出采样率；没保存过时 24 kHz。
    pub sample_rate: ExportSampleRate,
    /// 输出声道；没保存过时单声道。
    pub channels: ExportChannels,
}

/// 读到的设置加上自定义封面文件名（项目包内的相对路径）。
pub(crate) struct Stored {
    pub settings: ExportSettings,
    pub custom_cover: Option<String>,
    pub imported_cover: Option<String>,
}

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_string)
}

/// 从项目读设置，缺的字段用导入的元数据兜底。
pub(crate) fn load(p: &aw_project::Project) -> Result<Stored, ProjectError> {
    let book = p.book()?;
    let raw = p.book_setting(SETTINGS_KEY)?.unwrap_or(Value::Null);
    let meta = raw.get("metadata").cloned().unwrap_or(Value::Null);
    let field = |k: &str| text(&meta, k).unwrap_or_default();
    let metadata = ExportMetadata {
        title: text(&meta, "title").unwrap_or_else(|| book.title.clone()),
        author: text(&meta, "author").unwrap_or_else(|| book.author.clone().unwrap_or_default()),
        narrator: field("narrator"),
        year: field("year"),
        genre: field("genre"),
        description: field("description"),
    };
    let custom_cover = text(&raw, "custom_cover")
        .filter(|f| CUSTOM_COVER_NAMES.contains(&f.as_str()) && p.path().join(f).is_file());
    let imported_cover = book.cover_path.filter(|c| p.path().join(c).is_file());
    let default_cover = if imported_cover.is_some() {
        ExportCoverChoice::Imported
    } else {
        ExportCoverChoice::NoCover
    };
    let cover = match text(&raw, "cover").as_deref() {
        Some("imported") if imported_cover.is_some() => ExportCoverChoice::Imported,
        Some("custom") if custom_cover.is_some() => ExportCoverChoice::Custom,
        Some("none") => ExportCoverChoice::NoCover,
        _ => default_cover,
    };
    Ok(Stored {
        settings: ExportSettings {
            loudness: LoudnessPreset::from_key(
                text(&raw, "loudness").as_deref().unwrap_or_default(),
            ),
            metadata,
            cover,
            bitrate_kbps: raw
                .get("bitrate_kbps")
                .and_then(Value::as_u64)
                .and_then(|k| u32::try_from(k).ok())
                .filter(|k| BITRATE_RANGE_KBPS.contains(k))
                .unwrap_or(DEFAULT_BITRATE_KBPS),
            sample_rate: raw
                .get("sample_rate")
                .and_then(Value::as_u64)
                .and_then(ExportSampleRate::from_hz)
                .unwrap_or_default(),
            channels: raw
                .get("channels")
                .and_then(Value::as_u64)
                .and_then(ExportChannels::from_count)
                .unwrap_or_default(),
        },
        custom_cover,
        imported_cover,
    })
}

fn invalid(message: impl Into<String>) -> ProjectError {
    ProjectError::Invalid {
        message: message.into(),
    }
}

fn check_len(name: &str, value: &str, max: usize) -> Result<(), ProjectError> {
    if value.chars().count() > max {
        return Err(invalid(format!("{name}太长了（最多 {max} 个字）")));
    }
    Ok(())
}

/// 单行字段：控制字符（换行、制表、NUL 等）换成空格，再去掉首尾空白。
fn one_line(v: &str) -> String {
    v.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

/// 简介：统一成 `\n` 换行，其他控制字符换成空格，再去掉首尾空白。
fn multi_line(v: &str) -> String {
    v.replace("\r\n", "\n")
        .chars()
        .map(|c| if c.is_control() && c != '\n' { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

/// 年份为空，或是 `YYYY`、`YYYY-MM`、`YYYY-MM-DD`（播放器按日期解析 ©day）。
fn valid_year(y: &str) -> bool {
    let b = y.as_bytes();
    let digits = |r: std::ops::Range<usize>| b[r].iter().all(u8::is_ascii_digit);
    match b.len() {
        0 => true,
        4 => digits(0..4),
        7 => digits(0..4) && b[4] == b'-' && digits(5..7),
        10 => digits(0..4) && b[4] == b'-' && digits(5..7) && b[7] == b'-' && digits(8..10),
        _ => false,
    }
}

/// 清洗控制字符、去掉首尾空白，并检查长度和年份格式。
fn cleaned(m: &ExportMetadata) -> Result<ExportMetadata, ProjectError> {
    let out = ExportMetadata {
        title: one_line(&m.title),
        author: one_line(&m.author),
        narrator: one_line(&m.narrator),
        year: one_line(&m.year),
        genre: one_line(&m.genre),
        description: multi_line(&m.description),
    };
    if out.title.is_empty() {
        return Err(invalid("书名不能为空"));
    }
    if !valid_year(&out.year) {
        return Err(invalid("年份请写成 2026、2026-05 或 2026-05-01 的样子"));
    }
    for (name, v) in [
        ("书名", &out.title),
        ("作者", &out.author),
        ("朗读者", &out.narrator),
        ("类型", &out.genre),
    ] {
        check_len(name, v, MAX_FIELD_CHARS)?;
    }
    check_len("简介", &out.description, MAX_DESCRIPTION_CHARS)?;
    Ok(out)
}

fn store(
    p: &aw_project::Project,
    s: &ExportSettings,
    custom_cover: Option<&str>,
) -> Result<(), ProjectError> {
    let m = &s.metadata;
    let value = json!({
        "loudness": s.loudness.key(),
        "metadata": {
            "title": m.title, "author": m.author, "narrator": m.narrator,
            "year": m.year, "genre": m.genre, "description": m.description,
        },
        "cover": s.cover.key(),
        "custom_cover": custom_cover,
        "bitrate_kbps": s.bitrate_kbps,
        "sample_rate": s.sample_rate.hz(),
        "channels": s.channels.count(),
    });
    Ok(p.set_book_setting(SETTINGS_KEY, &value)?)
}

/// 校验后保存（书名不能为空；选的封面必须存在）。返回实际保存的设置（去掉了首尾空白）。
pub(crate) fn save(
    p: &aw_project::Project,
    settings: &ExportSettings,
) -> Result<ExportSettings, ProjectError> {
    let current = load(p)?;
    match settings.cover {
        ExportCoverChoice::Custom if current.custom_cover.is_none() => {
            return Err(invalid("还没有选择自定义封面图片"));
        }
        ExportCoverChoice::Imported if current.imported_cover.is_none() => {
            return Err(invalid("这本书导入时没有封面"));
        }
        _ => {}
    }
    check_bitrate(settings.bitrate_kbps).map_err(invalid)?;
    let clean = ExportSettings {
        metadata: cleaned(&settings.metadata)?,
        ..settings.clone()
    };
    store(p, &clean, current.custom_cover.as_deref())?;
    Ok(clean)
}

fn io_invalid(what: &str, e: &std::io::Error) -> ProjectError {
    invalid(format!("{what}：{}", aw_text::sys_error::io_message(e)))
}

/// 把图片复制进项目包作为自定义封面，并把封面来源改成自定义。
pub(crate) fn set_cover_image(
    p: &aw_project::Project,
    source: &Path,
) -> Result<ExportSettings, ProjectError> {
    let size = std::fs::metadata(source)
        .map_err(|e| io_invalid("读不到封面图片", &e))?
        .len();
    if size > MAX_COVER_BYTES {
        return Err(invalid("封面图片太大（最多 20 MB）"));
    }
    let bytes = std::fs::read(source).map_err(|e| io_invalid("读不到封面图片", &e))?;
    let ext = match aw_export::cover_format(&bytes) {
        Some(aw_export::CoverFormat::Jpeg) => "jpg",
        Some(aw_export::CoverFormat::Png) => "png",
        None => return Err(invalid("封面只支持 JPEG 或 PNG 图片")),
    };
    let name = format!("{CUSTOM_COVER_STEM}.{ext}");
    let dest = p.path().join(&name);
    let temp = p.path().join(format!("{name}.partial"));
    std::fs::write(&temp, &bytes)
        .and_then(|()| std::fs::rename(&temp, &dest))
        .map_err(|e| {
            let _ = std::fs::remove_file(&temp);
            io_invalid("保存封面失败", &e)
        })?;
    // 先写设置、再删另一种扩展名的旧图：写设置失败时旧图还在，设置仍指向它
    let current = load(p)?;
    let settings = ExportSettings {
        cover: ExportCoverChoice::Custom,
        ..current.settings
    };
    store(p, &settings, Some(&name))?;
    for other in CUSTOM_COVER_NAMES.iter().filter(|n| **n != name) {
        let _ = std::fs::remove_file(p.path().join(other));
    }
    Ok(settings)
}

/// 某个封面来源对应的图片文件（不存在时为 None）。
pub(crate) fn cover_file(
    stored: &Stored,
    dir: &Path,
    choice: ExportCoverChoice,
) -> Option<PathBuf> {
    match choice {
        ExportCoverChoice::Imported => stored.imported_cover.as_ref().map(|c| dir.join(c)),
        ExportCoverChoice::Custom => stored.custom_cover.as_ref().map(|c| dir.join(c)),
        ExportCoverChoice::NoCover => None,
    }
}

#[uniffi::export]
impl Project {
    /// 这本书的导出设置；没保存过的字段取导入时的书名、作者、封面，响度默认“标准”。
    pub fn export_settings(&self) -> Result<ExportSettings, ProjectError> {
        Ok(load(&*self.lock()?)?.settings)
    }

    /// 保存导出设置（下次导出和下次打开都用它）。返回去掉首尾空白后的设置。
    pub fn save_export_settings(
        &self,
        settings: ExportSettings,
    ) -> Result<ExportSettings, ProjectError> {
        save(&*self.lock()?, &settings)
    }

    /// 选一张 JPEG / PNG 作为导出封面：复制进项目包，封面来源改成自定义，返回新的设置。
    pub fn set_export_cover_image(&self, path: String) -> Result<ExportSettings, ProjectError> {
        set_cover_image(&*self.lock()?, Path::new(&path))
    }

    /// 某个封面来源的图片路径（界面预览用）；没有图片时为 nil。
    pub fn export_cover_path(
        &self,
        choice: ExportCoverChoice,
    ) -> Result<Option<String>, ProjectError> {
        let guard = self.lock()?;
        let stored = load(&guard)?;
        Ok(cover_file(&stored, guard.path(), choice).map(|p| p.to_string_lossy().into_owned()))
    }
}

/// 码率是否在允许范围内（保存设置和导出时都查）；不在时给中文说明。
pub(crate) fn check_bitrate(kbps: u32) -> Result<(), String> {
    if BITRATE_RANGE_KBPS.contains(&kbps) {
        return Ok(());
    }
    Err(format!(
        "码率 {kbps} kbps 不在 {}～{} kbps 之间",
        BITRATE_RANGE_KBPS.start(),
        BITRATE_RANGE_KBPS.end()
    ))
}
