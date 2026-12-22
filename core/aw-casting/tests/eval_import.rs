// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

use std::{path::Path, sync::atomic::AtomicBool};

use aw_casting::{Line, LineKind, eval::load_fixtures, lines_from_segments, rule_hints};
use aw_project::{CreateOptions, Project, Structure, create_project};
use aw_text::Lang;

const DATA: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../testdata/m3");
const SCRIPTS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts");

fn import(book: aw_import::ImportedBook) -> Vec<Line> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("import.awproj");
    let options = CreateOptions {
        structure: Structure::Flat,
        language: None,
    };
    create_project(&book, &path, &options, &mut |_| {}, &AtomicBool::new(false)).unwrap();
    let project = Project::open(&path).unwrap();
    let chapters = project.chapters().unwrap();
    assert_eq!(chapters.len(), 1);
    let segments = project.segments(chapters[0].id, 0, 1000).unwrap();
    assert!(segments.len() < 1000);
    lines_from_segments(&segments)
}

// 按正文锚点核对，不能把额外预测直接 zip 掉。台词必须覆盖完整金标单元。
fn key(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '“' | '”' | '"'))
        .collect()
}

fn check_harbor(format: &str, book: aw_import::ImportedBook) {
    let lines = import(book);
    let gold: Vec<(String, String)> =
        serde_json::from_str(include_str!("../../testdata/m3/harbor.gold.json")).unwrap();
    let hints = rule_hints(&lines, Lang::En);
    let detected = lines
        .iter()
        .filter(|l| l.kind == LineKind::Dialogue)
        .count();
    let (mut hits, mut spoken, mut assigned) = (0, 0, 0);
    for (kind, text) in &gold {
        let found: Vec<_> = lines
            .iter()
            .enumerate()
            .filter(|(_, l)| key(&l.text).contains(&key(text)))
            .collect();
        assert_eq!(found.len(), 1, "{format} {kind} {text} {lines:?}");
        let (i, line) = found[0];
        let extracted = line.kind == LineKind::Dialogue;
        if extracted {
            assert_eq!(key(&line.text), key(text));
        }
        if matches!(kind.as_str(), "direct" | "chorus") {
            hits += usize::from(extracted);
            spoken += 1;
        } else {
            assigned += usize::from(hints[i].as_ref().is_some_and(|h| h.candidate.is_some()));
        }
        if text.starts_with("Wait here") {
            assert!(line.segment_ids.len() >= 2, "{format} 未覆盖外层引号合并");
        }
        println!(
            "M3 import {format} {kind} detected={extracted} nominated={}",
            hints[i].as_ref().is_some_and(|h| h.candidate.is_some())
        );
    }
    println!(
        "M3 import {format} precision={hits}/{detected} recall={hits}/{spoken} narration_assigned={assigned}/{}",
        gold.len() - spoken
    );
    assert_eq!(
        (hits, detected, spoken, assigned),
        (2, 5, 3, usize::from(format == "pdf"))
    );
}

#[test]
fn raw_txt_and_epub() {
    for ext in ["txt", "epub"] {
        check_harbor(
            ext,
            aw_import::open_source(&Path::new(DATA).join(format!("harbor.{ext}"))).unwrap(),
        );
    }
}

#[cfg(target_os = "macos")]
#[test]
fn raw_pdf_via_pdfkit() {
    let path = Path::new(DATA).join("harbor.pdf");
    let cache = tempfile::tempdir().unwrap();
    let output = std::process::Command::new("swift")
        .arg("-module-cache-path")
        .arg(cache.path())
        .arg(Path::new(SCRIPTS).join("m3-pdf.swift"))
        .arg(&path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let pages = serde_json::from_slice(&output.stdout).unwrap();
    let pdf = aw_import::PdfExtract {
        pages,
        ..Default::default()
    };
    check_harbor("pdf", aw_import::import_pdf_extracted(&path, &pdf).unwrap());
}

#[test]
fn negation_keeps_the_extra_prediction_after_import() {
    let root = Path::new(SCRIPTS).join("fixtures/casting");
    let f = load_fixtures(&root)
        .unwrap()
        .into_iter()
        .find(|f| f.id == "en-03")
        .unwrap();
    let mut expected: Vec<_> = f
        .gold
        .segments
        .iter()
        .filter(|g| g.kind == "dialogue")
        .map(|g| key(&f.lines[g.index].text))
        .collect();
    assert_eq!(expected.len(), 14);
    let lines = import(aw_import::open_source(&root.join("en-03.txt")).unwrap());
    let hints = rule_hints(&lines, Lang::En);
    let mut extra = vec![];
    for (i, l) in lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.kind == LineKind::Dialogue)
    {
        let text = key(&l.text);
        if expected.first() == Some(&text) {
            expected.remove(0);
        } else {
            extra.push((text, hints[i].as_ref().unwrap().candidate.clone()));
        }
    }
    assert!(expected.is_empty(), "{expected:?} {extra:?}");
    assert_eq!(extra, vec![("perhapsnever,".into(), None)]);
    println!("M3 import en-03 precision=14/15 recall=14/14 negation_assigned=0/1");
}
