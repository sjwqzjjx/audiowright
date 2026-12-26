// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 角色表合并、两步 schema 与本地校验、分批。

use aw_casting::{
    Line, LineKind, Roster, RosterEntry, lines_schema, make_batches, normalize_name, parse_lines,
    parse_roster, roster_schema,
};
use aw_project::{AgeGroup, Emotion, Gender};

fn entry(name: &str, aliases: &[&str]) -> RosterEntry {
    RosterEntry {
        person_id: None,
        name: name.into(),
        aliases: aliases.iter().map(|s| s.to_string()).collect(),
        gender: Gender::Unknown,
        age: AgeGroup::Unknown,
        description: String::new(),
        existing_id: None,
        first_seen_segment: None,
    }
}

fn speakers(names: &[&str]) -> Vec<String> {
    names.iter().map(|s| s.to_string()).collect()
}

#[test]
fn schema_field_order() {
    let s = lines_schema(3, &speakers(&["林舟", "未知"]));
    let pos = |k: &str| s.find(&format!("\"{k}\"")).unwrap();
    assert!(pos("speaker") < pos("emotion"));
    assert!(pos("emotion") < pos("intensity"));
    assert!(pos("intensity") < pos("confidence"));
    assert!(s.contains("\"minItems\":3,\"maxItems\":3"));
    assert!(s.contains("[\"林舟\",\"未知\"]"));
    assert!(s.contains("\"fearful\""));
    serde_json::from_str::<serde_json::Value>(&s).unwrap();
    let r = roster_schema(5);
    // 本批开口说话的角色不会多于台词句数：数组有上限，小模型重复列角色时也能停下
    assert!(r.contains("\"type\":\"array\",\"maxItems\":5,"), "{r}");
    let pos = |k: &str| r.find(&format!("\"{k}\"")).unwrap();
    assert!(pos("name") < pos("aliases"));
    assert!(pos("aliases") < pos("gender"));
    assert!(pos("gender") < pos("age"));
    assert!(pos("age") < pos("description"));
    serde_json::from_str::<serde_json::Value>(&r).unwrap();
}

#[test]
fn schema_escapes_names() {
    let s = lines_schema(1, &speakers(&["O\"Hara", "未知"]));
    serde_json::from_str::<serde_json::Value>(&s).unwrap();
}

#[test]
fn parse_lines_ok() {
    let json = r#"{"lines":[{"speaker":"林舟","emotion":"angry","intensity":0.8,"confidence":0.95},
                           {"speaker":"未知","emotion":"neutral","intensity":0.2,"confidence":0.3}]}"#;
    let v = parse_lines(json, 2, &speakers(&["林舟", "未知"])).unwrap();
    assert_eq!(v[0].speaker, "林舟");
    assert_eq!(v[0].emotion, Emotion::Angry);
    assert!((v[1].confidence - 0.3).abs() < 1e-6);
}

#[test]
fn parse_lines_rejects_wrong_len() {
    let json =
        r#"{"lines":[{"speaker":"林舟","emotion":"angry","intensity":0.8,"confidence":0.9}]}"#;
    let err = parse_lines(json, 2, &speakers(&["林舟"])).unwrap_err();
    assert!(err.contains("2"), "{err}");
}

#[test]
fn rejects_unknown_speaker() {
    let json = r#"{"lines":[{"speaker":"他","emotion":"angry","intensity":0.8,"confidence":0.9}]}"#;
    let err = parse_lines(json, 1, &speakers(&["林舟"])).unwrap_err();
    assert!(err.contains("他"), "{err}");
    let json = r#"{"lines":[{"speaker":"林舟","emotion":"joy","intensity":0.8,"confidence":0.9}]}"#;
    assert!(parse_lines(json, 1, &speakers(&["林舟"])).is_err());
}

#[test]
fn rejects_out_of_range() {
    let json = r#"{"lines":[{"speaker":"林舟","emotion":"sad","intensity":1.5,"confidence":0.9}]}"#;
    assert!(parse_lines(json, 1, &speakers(&["林舟"])).is_err());
    assert!(parse_lines("不是 JSON", 1, &speakers(&["林舟"])).is_err());
}

#[test]
fn parse_roster_ok_and_invalid() {
    let json = r#"{"characters":[{"name":"柳三娘","aliases":["三娘"],"gender":"female","age":"adult","description":"老板娘"}]}"#;
    let r = parse_roster(json).unwrap();
    assert_eq!(r[0].name, "柳三娘");
    assert_eq!(r[0].gender, Gender::Female);
    assert_eq!(r[0].aliases, vec!["三娘".to_string()]);
    let bad = r#"{"characters":[{"name":"","aliases":[],"gender":"female","age":"adult","description":""}]}"#;
    assert!(parse_roster(bad).is_err());
    let bad = r#"{"characters":[{"name":"甲","aliases":[],"gender":"woman","age":"adult","description":""}]}"#;
    assert!(parse_roster(bad).is_err());
}

#[test]
fn roster_merges_by_alias() {
    let mut r = Roster::new(vec![entry("柳三娘", &[])]);
    let mut found = entry("三娘", &["柳三娘", "老板娘"]);
    found.gender = Gender::Female;
    r.merge_step1(vec![found, entry("萧寒", &[])]);
    assert_eq!(r.entries().len(), 2);
    let liu = r.resolve("三娘").unwrap();
    assert_eq!(liu.name, "柳三娘");
    assert_eq!(liu.gender, Gender::Female);
    assert!(liu.aliases.contains(&"老板娘".to_string()));
    assert!(r.resolve("老板娘").is_some());
    assert!(r.resolve("段七").is_none());
}

#[test]
fn normalize_fullwidth() {
    assert_eq!(
        normalize_name(" Ｍｒ． Ｂｅｎｎｅｔ "),
        normalize_name("mr bennet")
    );
    assert_eq!(normalize_name("林 舟"), "林舟");
}

#[test]
fn merge_suggestion_substring() {
    let r = Roster::new(vec![
        entry("王建国", &[]),
        entry("建国", &[]),
        entry("萧寒", &[]),
    ]);
    let s = r.merge_suggestions();
    assert_eq!(s, vec![("建国".to_string(), "王建国".to_string())]);
}

#[test]
fn mutual_alias_becomes_suggestion() {
    let mut r = Roster::new(vec![entry("周砚", &[]), entry("周总", &[])]);
    // LLM 说“周砚”又叫“周总”：两个已有条目都命中，不自动合并，进合并建议
    r.merge_step1(vec![entry("周砚", &["周总"])]);
    assert_eq!(r.entries().len(), 2);
    assert!(
        r.merge_suggestions()
            .contains(&("周总".to_string(), "周砚".to_string()))
    );
}

fn line(kind: LineKind, i: usize) -> Line {
    Line {
        kind,
        para: i as u32,
        text: format!("第{i}行"),
        segment_ids: vec![i as i64],
        note: None,
    }
}

#[test]
fn batches_cap_40_dialogue_with_context() {
    let lines: Vec<Line> = (0..100).map(|i| line(LineKind::Dialogue, i)).collect();
    let b = make_batches(9, &lines, 40, 10);
    assert_eq!(b.len(), 3);
    assert_eq!(b[0].lines.len(), 40);
    assert!(b[0].context.is_empty());
    assert_eq!(b[1].start, 40);
    assert_eq!(b[1].context.len(), 10);
    assert_eq!(b[1].context[0].text, "第30行");
    assert_eq!(b[2].lines.len(), 20);
    assert_eq!(b[2].no, 2);
    assert_eq!(b[2].chapter_id, 9);
}

#[test]
fn trailing_narration_stays_with_previous_dialogue() {
    let mut lines = vec![line(LineKind::Narration, 0)];
    lines.extend((1..3).map(|i| line(LineKind::Dialogue, i)));
    lines.push(line(LineKind::Narration, 3));
    lines.push(line(LineKind::Dialogue, 4));
    let b = make_batches(1, &lines, 2, 10);
    assert_eq!(b.len(), 2);
    assert_eq!(
        b[0].lines.len(),
        4,
        "第 2 句台词后的旁白（说话标签）留在本批"
    );
    assert_eq!(b[1].lines.len(), 1);
    let narration_only = vec![line(LineKind::Narration, 0)];
    assert!(make_batches(1, &narration_only, 40, 10).is_empty());
}

#[test]
fn shared_generic_alias_does_not_merge() {
    let mut r = Roster::new(vec![]);
    r.merge_step1(vec![
        entry("Jo", &["bookworm", "sister"]),
        entry("Meg", &["sister", "teacher"]),
        entry("Amy", &["little Amy", "sister"]),
    ]);
    assert_eq!(r.entries().len(), 3);
    assert!(
        r.resolve("sister").is_none(),
        "多人共用的称呼不能解析到某一个人"
    );
    assert_eq!(r.resolve("little Amy").unwrap().name, "Amy");
    // 后续批次里只有别名重叠（不是名字）也不合并
    r.merge_step1(vec![entry("Beth", &["sister"])]);
    assert_eq!(r.entries().len(), 4);
}
