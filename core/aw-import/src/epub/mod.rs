// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! EPUB 2 / 3 导入：zip + quick-xml 自己读，不用现成的 EPUB crate（设计 §4 方案 C）。

mod assemble;
mod drm;
mod opf;
mod path;
mod toc;
mod xhtml;
mod xml;

use std::fs::File;
use std::io::Read;
use std::path::Path;

use aw_text::{Lang, detect_lang};
use zip::ZipArchive;

use crate::build::{BookBuilder, BookMeta};
use crate::{ImportError, ImportedBook, SourceFormat};
use assemble::{CutPoints, PlanNode, Target, flatten, same_title};
use opf::Package;
use path::resolve;
use toc::TocEntry;
use xhtml::Block;

const PREFACE_TITLE: &str = "正文前";
/// 没有语言元数据时，检测用的正文样本长度。
const DETECT_SAMPLE_CHARS: usize = 4000;

struct Epub {
    zip: ZipArchive<File>,
}

impl Epub {
    fn read_bytes(&mut self, name: &str) -> Option<Vec<u8>> {
        let mut f = self.zip.by_name(name).ok()?;
        let mut buf = Vec::new();
        f.read_to_end(&mut buf).ok()?;
        Some(buf)
    }

    fn has(&self, name: &str) -> bool {
        self.zip.index_for_name(name).is_some()
    }

    /// 商店 DRM（Adobe ADEPT、Apple FairPlay 等）加密的书直接拒绝。
    fn check_drm(&mut self) -> Result<(), ImportError> {
        if drm::DRM_MARKERS.iter().any(|m| self.has(m)) {
            return Err(ImportError::Protected);
        }
        match self.read_text(drm::ENCRYPTION_XML) {
            Some(src) if drm::encryption_is_drm(&src) => Err(ImportError::Protected),
            _ => Ok(()),
        }
    }

    fn read_text(&mut self, name: &str) -> Option<String> {
        self.read_bytes(name)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
    }
}

/// 每个目录节点收集到的正文和图片。
#[derive(Default, Clone)]
struct Collected {
    paragraphs: Vec<String>,
    images: Vec<String>,
}

pub fn read(path: &Path) -> Result<ImportedBook, ImportError> {
    let file = File::open(path)?;
    let zip = ZipArchive::new(file)
        .map_err(|e| ImportError::Corrupt(format!("不是有效的 EPUB（zip）文件：{e}")))?;
    let mut epub = Epub { zip };
    epub.check_drm()?;
    let container = epub
        .read_text("META-INF/container.xml")
        .ok_or_else(|| ImportError::Corrupt("缺少 META-INF/container.xml".into()))?;
    let opf_path = opf::rootfile(&container)
        .ok_or_else(|| ImportError::Corrupt("container.xml 里没有 rootfile".into()))?;
    let opf_src = epub
        .read_text(&opf_path)
        .ok_or_else(|| ImportError::Corrupt(format!("找不到 OPF 文件 {opf_path}")))?;
    let pkg = opf::parse_opf(&opf_src, &opf_path);
    let (toc, toc_file) = read_toc(&mut epub, &pkg);
    let mut builder = BookBuilder::default();
    let (plan, collected, preface) = if toc.is_empty() {
        spine_as_chapters(&mut epub, &pkg, &mut builder)
    } else {
        let plan = flatten(&toc);
        let (collected, preface) = collect(&mut epub, &pkg, &plan, &toc_file, &mut builder);
        (plan, collected, preface)
    };
    let language = book_language(&pkg, &collected, &preface);
    emit(&mut epub, &mut builder, &plan, collected, preface);
    let cover = pkg.cover_path.as_deref().and_then(|p| epub.read_bytes(p));
    let title = pkg.title.clone().unwrap_or_else(|| {
        path.file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    });
    Ok(builder.finish(BookMeta {
        source_path: path.to_path_buf(),
        format: SourceFormat::Epub,
        title,
        author: pkg.author.clone(),
        language,
        cover,
    }))
}

/// 先读 nav.xhtml，没有或为空再读 toc.ncx。返回目录和目录文件路径（解析 href 的基准）。
fn read_toc(epub: &mut Epub, pkg: &Package) -> (Vec<TocEntry>, String) {
    if let Some(nav) = &pkg.nav_path {
        let entries = epub
            .read_text(nav)
            .map(|s| toc::parse_nav(&s))
            .unwrap_or_default();
        if !entries.is_empty() {
            return (entries, nav.clone());
        }
    }
    if let Some(ncx) = &pkg.ncx_path {
        let entries = epub
            .read_text(ncx)
            .map(|s| toc::parse_ncx(&s))
            .unwrap_or_default();
        if !entries.is_empty() {
            return (entries, ncx.clone());
        }
    }
    (Vec::new(), String::new())
}

/// 按 spine 顺序读每个文件，把段落和图片分给当前目录节点。
fn collect(
    epub: &mut Epub,
    pkg: &Package,
    plan: &[PlanNode],
    toc_file: &str,
    builder: &mut BookBuilder,
) -> (Vec<Collected>, Collected) {
    let cuts = CutPoints::new(plan, toc_file);
    let mut collected = vec![Collected::default(); plan.len()];
    let mut preface = Collected::default();
    let mut current = Target::Preface;
    for file in &pkg.spine {
        let Some(src) = epub.read_text(file) else {
            builder.warn(format!("EPUB 里缺少文件 {file}，已跳过"));
            continue;
        };
        if let Some(i) = cuts.at(file, None) {
            current = Target::Plan(i);
        }
        let parsed = xhtml::parse(&src, &cuts.anchors_in(file));
        if let Some(err) = parsed.error {
            builder.warn(format!("{file} 格式有误，可能缺少部分内容：{err}"));
        }
        for block in parsed.blocks {
            let slot = match current {
                Target::Plan(i) => &mut collected[i],
                Target::Preface => &mut preface,
            };
            match block {
                Block::Anchor(id) => {
                    if let Some(i) = cuts.at(file, Some(&id)) {
                        current = Target::Plan(i);
                    }
                }
                Block::Para(p) => slot.paragraphs.push(p),
                Block::Image(src) => slot.images.push(resolve(file, &src).0),
            }
        }
    }
    (collected, preface)
}

/// 没有目录：spine 里每个文件一章，标题取文件里第一个 h1–h3，没有就叫“第 N 章”。
fn spine_as_chapters(
    epub: &mut Epub,
    pkg: &Package,
    builder: &mut BookBuilder,
) -> (Vec<PlanNode>, Vec<Collected>, Collected) {
    let mut plan = Vec::new();
    let mut collected = Vec::new();
    for (n, file) in pkg.spine.iter().enumerate() {
        let Some(src) = epub.read_text(file) else {
            builder.warn(format!("EPUB 里缺少文件 {file}，已跳过"));
            continue;
        };
        let parsed = xhtml::parse(&src, &Default::default());
        let title = parsed
            .first_heading
            .clone()
            .unwrap_or_else(|| format!("第 {} 章", n + 1));
        let mut c = Collected::default();
        for block in parsed.blocks {
            match block {
                Block::Para(p) => c.paragraphs.push(p),
                Block::Image(src) => c.images.push(resolve(file, &src).0),
                Block::Anchor(_) => {}
            }
        }
        plan.push(PlanNode::Chapter {
            title,
            href: Some(file.clone()),
            volume: None,
        });
        collected.push(c);
    }
    builder.warn("EPUB 没有目录，已按文件分章，请在预览里检查");
    (plan, collected, Collected::default())
}

fn book_language(pkg: &Package, collected: &[Collected], preface: &Collected) -> Lang {
    if let Some(lang) = pkg.language.as_deref().and_then(Lang::from_code) {
        return lang;
    }
    let mut sample = String::new();
    for p in preface
        .paragraphs
        .iter()
        .chain(collected.iter().flat_map(|c| &c.paragraphs))
    {
        if sample.chars().count() >= DETECT_SAMPLE_CHARS {
            break;
        }
        sample.push_str(p);
    }
    detect_lang(&sample, Lang::Zh)
}

/// 按目录顺序建卷和章。卷自身的正文建成卷下第一章（计划 R3），第一张图作卷封面。
fn emit(
    epub: &mut Epub,
    builder: &mut BookBuilder,
    plan: &[PlanNode],
    collected: Vec<Collected>,
    preface: Collected,
) {
    if !preface.paragraphs.is_empty() {
        let id = builder.add_chapter(PREFACE_TITLE, None, None, preface.paragraphs);
        builder.mark_front(id);
    }
    let mut volume_ids: Vec<Option<u32>> = vec![None; plan.len()];
    for (i, (node, c)) in plan.iter().zip(collected).enumerate() {
        match node {
            PlanNode::Volume { title, href } => {
                let cover = c.images.first().and_then(|p| epub.read_bytes(p));
                let id = builder.add_volume(title, href.clone(), cover);
                volume_ids[i] = Some(id);
                if !c.paragraphs.is_empty() {
                    builder.add_chapter(title, Some(id), href.clone(), dedup(title, c.paragraphs));
                }
            }
            PlanNode::Chapter {
                title,
                href,
                volume,
            } => {
                let parent = volume.and_then(|v| volume_ids[v]);
                builder.add_chapter(title, parent, href.clone(), dedup(title, c.paragraphs));
            }
        }
    }
}

fn dedup(title: &str, mut paragraphs: Vec<String>) -> Vec<String> {
    if paragraphs.first().is_some_and(|p| same_title(p, title)) {
        paragraphs.remove(0);
    }
    paragraphs
}
