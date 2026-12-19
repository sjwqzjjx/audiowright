// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 选章、分文件、定文件名主体、元数据标题和章节标题。只看项目元数据，不读音频。

use aw_export::FileKind;
use aw_project::{BookInfo, ChapterInfo, Structure, VolumeInfo};

use super::ExportSplit;
use super::naming::sanitize_file_name;

/// M4B 章节数上限（chpl 只有 1 字节计数）。
pub(crate) const MAX_CHAPTERS: usize = 255;
/// 每章文件序号的最少位数。
const MIN_NUMBER_WIDTH: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileChapter {
    pub chapter_id: i64,
    /// 写进 M4B 章节轨的标题（M4A 时就是文件的标题）。
    pub title: String,
}

/// 一个要写的输出文件。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FilePlan {
    /// 已替换非法字符、不带后缀的文件名主体（还没处理重名）。
    pub base_name: String,
    pub kind: FileKind,
    /// 元数据里的标题。
    pub meta_title: String,
    pub chapters: Vec<FileChapter>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LayoutError {
    Nothing(String),
    TooManyChapters(String),
}

/// 按卷章时用章名，直接按章时用“卷名 · 章名”（`display_title`）。
fn structured_title(book: &BookInfo, c: &ChapterInfo) -> String {
    match book.structure {
        Structure::Volumes => c.title.clone(),
        Structure::Flat => c.display_title.clone(),
    }
}

fn volume_title(volumes: &[VolumeInfo], id: Option<i64>) -> Option<&str> {
    id.and_then(|id| volumes.iter().find(|v| v.id == id))
        .map(|v| v.title.as_str())
}

fn whole_book(book: &BookInfo, volumes: &[VolumeInfo], chapters: &[&ChapterInfo]) -> FilePlan {
    let items = chapters
        .iter()
        .map(|c| FileChapter {
            chapter_id: c.id,
            title: match volume_title(volumes, c.volume_id) {
                Some(v) => format!("{v} · {}", c.title),
                None => c.title.clone(),
            },
        })
        .collect();
    FilePlan {
        base_name: sanitize_file_name(&book.title),
        kind: FileKind::M4b,
        meta_title: book.title.clone(),
        chapters: items,
    }
}

fn per_volume(book: &BookInfo, volumes: &[VolumeInfo], chapters: &[&ChapterInfo]) -> Vec<FilePlan> {
    let mut groups: Vec<(Option<i64>, Vec<&ChapterInfo>)> = Vec::new();
    for c in chapters {
        match groups.iter_mut().find(|(v, _)| *v == c.volume_id) {
            Some((_, list)) => list.push(c),
            None => groups.push((c.volume_id, vec![c])),
        }
    }
    groups
        .into_iter()
        .map(|(vol, list)| {
            let (base, meta) = match volume_title(volumes, vol) {
                Some(v) => (
                    format!("{} - {v}", book.title),
                    format!("{} · {v}", book.title),
                ),
                None => (book.title.clone(), book.title.clone()),
            };
            FilePlan {
                base_name: sanitize_file_name(&base),
                kind: FileKind::M4b,
                meta_title: meta,
                chapters: list
                    .iter()
                    .map(|c| FileChapter {
                        chapter_id: c.id,
                        title: structured_title(book, c),
                    })
                    .collect(),
            }
        })
        .collect()
}

fn per_chapter(book: &BookInfo, chapters: &[&ChapterInfo]) -> Vec<FilePlan> {
    let width = chapters.len().to_string().len().max(MIN_NUMBER_WIDTH);
    chapters
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let title = structured_title(book, c);
            FilePlan {
                base_name: sanitize_file_name(&format!(
                    "{} - {:0width$} {title}",
                    book.title,
                    i + 1
                )),
                kind: FileKind::M4a,
                meta_title: title.clone(),
                chapters: vec![FileChapter {
                    chapter_id: c.id,
                    title,
                }],
            }
        })
        .collect()
}

fn check_chapter_count(files: &[FilePlan], split: ExportSplit) -> Result<(), LayoutError> {
    let Some(big) = files.iter().find(|f| f.chapters.len() > MAX_CHAPTERS) else {
        return Ok(());
    };
    let n = big.chapters.len();
    Err(LayoutError::TooManyChapters(match split {
        ExportSplit::PerVolume => format!(
            "「{}」有 {n} 章，超过 M4B 的上限 {MAX_CHAPTERS} 章；请改用每章一个文件",
            big.meta_title
        ),
        _ => format!("整本有 {n} 章，超过 M4B 的上限 {MAX_CHAPTERS} 章；请改用每卷一个文件"),
    }))
}

/// 定下要写哪些文件。只导出朗读的章；给了 `volume_ids` 时只要这些卷里的章。
pub(crate) fn plan_files(
    book: &BookInfo,
    volumes: &[VolumeInfo],
    chapters: &[ChapterInfo],
    split: ExportSplit,
    volume_ids: Option<&[i64]>,
) -> Result<Vec<FilePlan>, LayoutError> {
    let selected: Vec<&ChapterInfo> = chapters
        .iter()
        .filter(|c| c.narrate)
        .filter(|c| volume_ids.is_none_or(|ids| c.volume_id.is_some_and(|v| ids.contains(&v))))
        .collect();
    if selected.is_empty() {
        return Err(LayoutError::Nothing(
            "没有要导出的章（只导出勾选了朗读的章）".into(),
        ));
    }
    let files = match split {
        ExportSplit::WholeBook => vec![whole_book(book, volumes, &selected)],
        ExportSplit::PerVolume => per_volume(book, volumes, &selected),
        ExportSplit::PerChapter => per_chapter(book, &selected),
    };
    check_chapter_count(&files, split)?;
    Ok(files)
}

#[cfg(test)]
mod tests {
    use aw_project::ChapterKind;

    use super::*;

    fn book(structure: Structure) -> BookInfo {
        BookInfo {
            title: "西游/记".into(),
            author: Some("吴承恩".into()),
            language: aw_text::Lang::Zh,
            structure,
            cover_path: None,
            source_path: String::new(),
            normalizer_version: 1,
            created_at: 0,
            updated_at: 0,
        }
    }

    fn vols() -> Vec<VolumeInfo> {
        (1..=2)
            .map(|i| VolumeInfo {
                id: i,
                idx: (i - 1) as u32,
                title: format!("第{i}卷"),
                cover_path: None,
                chapter_count: 2,
            })
            .collect()
    }

    fn chapter(id: i64, volume: Option<i64>, narrate: bool, flat: bool) -> ChapterInfo {
        let title = format!("章{id}");
        let display_title = match (flat, volume) {
            (true, Some(v)) => format!("第{v}卷 · {title}"),
            _ => title.clone(),
        };
        ChapterInfo {
            id,
            volume_id: volume,
            idx: id as u32,
            title,
            display_title,
            kind: ChapterKind::Body,
            narrate,
            char_count: 10,
            est_duration_ms: 1000,
            segment_count: 3,
        }
    }

    fn chapters(flat: bool) -> Vec<ChapterInfo> {
        vec![
            chapter(10, None, false, flat),
            chapter(11, Some(1), true, flat),
            chapter(12, Some(1), true, flat),
            chapter(13, Some(2), true, flat),
            chapter(14, Some(2), false, flat),
        ]
    }

    fn titles(f: &FilePlan) -> Vec<&str> {
        f.chapters.iter().map(|c| c.title.as_str()).collect()
    }

    #[test]
    fn whole_book_with_volumes_uses_volume_dot_chapter() {
        let b = book(Structure::Volumes);
        let files =
            plan_files(&b, &vols(), &chapters(false), ExportSplit::WholeBook, None).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].base_name, "西游_记");
        assert_eq!(files[0].meta_title, "西游/记");
        assert_eq!(files[0].kind, FileKind::M4b);
        assert_eq!(
            titles(&files[0]),
            ["第1卷 · 章11", "第1卷 · 章12", "第2卷 · 章13"]
        );
    }

    #[test]
    fn per_volume_titles_follow_structure() {
        let b = book(Structure::Volumes);
        let files =
            plan_files(&b, &vols(), &chapters(false), ExportSplit::PerVolume, None).unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].base_name, "西游_记 - 第1卷");
        assert_eq!(files[0].meta_title, "西游/记 · 第1卷");
        assert_eq!(titles(&files[0]), ["章11", "章12"]);
        let flat = book(Structure::Flat);
        let files = plan_files(
            &flat,
            &vols(),
            &chapters(true),
            ExportSplit::PerVolume,
            None,
        )
        .unwrap();
        assert_eq!(titles(&files[1]), ["第2卷 · 章13"]);
    }

    #[test]
    fn per_chapter_numbers_and_m4a() {
        let b = book(Structure::Volumes);
        let files =
            plan_files(&b, &vols(), &chapters(false), ExportSplit::PerChapter, None).unwrap();
        let names: Vec<&str> = files.iter().map(|f| f.base_name.as_str()).collect();
        assert_eq!(
            names,
            [
                "西游_记 - 001 章11",
                "西游_记 - 002 章12",
                "西游_记 - 003 章13"
            ]
        );
        assert!(
            files
                .iter()
                .all(|f| f.kind == FileKind::M4a && f.chapters.len() == 1)
        );
        assert_eq!(files[2].meta_title, "章13");
    }

    #[test]
    fn volume_filter_and_nothing() {
        let b = book(Structure::Volumes);
        let files = plan_files(
            &b,
            &vols(),
            &chapters(false),
            ExportSplit::WholeBook,
            Some(&[2]),
        )
        .unwrap();
        assert_eq!(titles(&files[0]), ["第2卷 · 章13"]);
        let none = plan_files(
            &b,
            &vols(),
            &chapters(false),
            ExportSplit::WholeBook,
            Some(&[9]),
        );
        assert!(matches!(none, Err(LayoutError::Nothing(_))));
    }

    #[test]
    fn book_without_volumes_per_volume_is_one_file() {
        let b = book(Structure::Volumes);
        let list = vec![chapter(1, None, true, false), chapter(2, None, true, false)];
        let files = plan_files(&b, &[], &list, ExportSplit::PerVolume, None).unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].base_name, "西游_记");
        let whole = plan_files(&b, &[], &list, ExportSplit::WholeBook, None).unwrap();
        assert_eq!(titles(&whole[0]), ["章1", "章2"]);
    }

    #[test]
    fn too_many_chapters_suggests_split() {
        let b = book(Structure::Volumes);
        let list: Vec<ChapterInfo> = (0..256).map(|i| chapter(i, Some(1), true, false)).collect();
        let Err(LayoutError::TooManyChapters(msg)) =
            plan_files(&b, &vols(), &list, ExportSplit::WholeBook, None)
        else {
            panic!("应报章节太多");
        };
        assert!(msg.contains("256") && msg.contains("每卷一个文件"), "{msg}");
        let Err(LayoutError::TooManyChapters(msg)) =
            plan_files(&b, &vols(), &list, ExportSplit::PerVolume, None)
        else {
            panic!("应报章节太多");
        };
        assert!(msg.contains("每章一个文件"), "{msg}");
        let ok: Vec<ChapterInfo> = list.into_iter().take(255).collect();
        assert!(plan_files(&b, &vols(), &ok, ExportSplit::WholeBook, None).is_ok());
    }
}
