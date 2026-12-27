// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 角色、改说话人、批量改、情绪、审核应用事务。

mod common;

use aw_project::{
    AgeGroup, ApplyPlan, Emotion, Gender, PlanCharacter, PlanLine, Project, SegmentKind,
    SegmentStatus, VoiceCandidate,
};

const BOOK: &str = "第一章 开始\n\n林舟说：“走吧。”\n\n苏晴问：“去哪？”\n\n林舟说：“回家。”\n\n第二章 继续\n\n林舟说：“又见面了。”\n";

fn open() -> (tempfile::TempDir, Project) {
    let dir = tempfile::tempdir().unwrap();
    let (path, _) = common::create(dir.path(), BOOK);
    (dir, Project::open(&path).unwrap())
}

fn dialogue(p: &Project, chapter: usize) -> Vec<aw_project::SegmentInfo> {
    let ch = p.chapters().unwrap()[chapter].id;
    p.segments(ch, 0, 100)
        .unwrap()
        .into_iter()
        .filter(|s| s.kind == SegmentKind::Dialogue)
        .collect()
}

/// 把句子都标为已就绪、rev 记下来，便于检查是否被置过时。
fn mark_ready(p: &Project) {
    let conn = rusqlite::Connection::open(p.path().join("project.sqlite")).unwrap();
    conn.execute("UPDATE segment SET status = 'Ready'", [])
        .unwrap();
}

fn character(key: &str, existing: Option<i64>, gender: Gender) -> PlanCharacter {
    PlanCharacter {
        key: key.into(),
        existing_id: existing,
        name: key.into(),
        aliases: vec![format!("小{key}")],
        gender,
        age: AgeGroup::Young,
        description: "测试".into(),
    }
}

fn line(segment_id: i64, key: Option<&str>, emotion: Emotion) -> PlanLine {
    PlanLine {
        segment_id,
        character_key: key.map(Into::into),
        emotion,
        intensity: 0.8,
        confidence: 0.7,
    }
}

/// 台词数和平均把握各自只算自己的台词；没台词的角色是 0 句、没有把握，换走之后归零。
#[test]
fn line_counts_and_confidence_belong_to_each_character() {
    let (_d, p) = open();
    let add = |name| {
        p.add_character(name, Gender::Unknown, AgeGroup::Unknown)
            .unwrap()
    };
    let (lin, su, idle) = (add("林舟"), add("苏晴"), add("路人"));
    let lines = dialogue(&p, 0);
    p.set_segment_speaker(lines[0].id, lin).unwrap();
    p.set_segment_speaker(lines[1].id, su).unwrap();
    p.set_segment_speaker(lines[2].id, lin).unwrap();
    let conn = rusqlite::Connection::open(p.path().join("project.sqlite")).unwrap();
    for (i, value) in [0.5, 0.25, 1.0].into_iter().enumerate() {
        conn.execute(
            "UPDATE segment SET confidence = ?1 WHERE id = ?2",
            rusqlite::params![value, lines[i].id],
        )
        .unwrap();
    }
    let of = |id| {
        let all = p.characters().unwrap();
        let c = all.iter().find(|c| c.id == id).unwrap();
        (c.line_count, c.avg_confidence)
    };
    assert_eq!(of(lin), (2, Some(0.75)));
    assert_eq!(of(su), (1, Some(0.25)));
    assert_eq!(of(idle), (0, None));
    p.set_segment_speaker(lines[1].id, lin).unwrap();
    assert_eq!(of(su), (0, None));
    assert_eq!(of(lin).0, 3);
}

#[test]
fn add_character_rejects_duplicates() {
    let (_d, p) = open();
    let id = p
        .add_character("林舟", Gender::Male, AgeGroup::Young)
        .unwrap();
    assert!(
        p.add_character(" 林舟 ", Gender::Male, AgeGroup::Young)
            .is_err()
    );
    assert!(p.add_character("", Gender::Male, AgeGroup::Young).is_err());
    let c = p.characters().unwrap();
    assert!(c[0].is_narrator);
    assert!(c.iter().any(|c| c.id == id && c.gender == Gender::Male));
}

#[test]
fn set_segment_speaker_locks() {
    let (_d, p) = open();
    mark_ready(&p);
    let lin = p
        .add_character("林舟", Gender::Male, AgeGroup::Young)
        .unwrap();
    let d = dialogue(&p, 0);
    assert_eq!(p.set_segment_speaker(d[0].id, lin).unwrap(), 1);
    let s = p.segment(d[0].id).unwrap();
    assert_eq!(s.character_id, Some(lin));
    assert!(s.speaker_locked);
    assert_eq!(s.status, SegmentStatus::Stale);
    assert_eq!(p.segment(d[1].id).unwrap().status, SegmentStatus::Ready);
    // 同一个人再设一次：不再置过时
    mark_ready(&p);
    assert_eq!(p.set_segment_speaker(d[0].id, lin).unwrap(), 0);
    assert_eq!(p.segment(d[0].id).unwrap().status, SegmentStatus::Ready);
    assert!(
        p.set_segment_speaker(d[0].id, 9999).is_err(),
        "别的书 / 不存在的角色"
    );
    assert_eq!(
        p.characters()
            .unwrap()
            .iter()
            .find(|c| c.id == lin)
            .unwrap()
            .line_count,
        1
    );
}

#[test]
fn reassign_in_chapter_skips_locked() {
    let (_d, p) = open();
    let narrator = p.characters().unwrap()[0].id;
    let lin = p
        .add_character("林舟", Gender::Male, AgeGroup::Young)
        .unwrap();
    let su = p
        .add_character("苏晴", Gender::Female, AgeGroup::Young)
        .unwrap();
    let d = dialogue(&p, 0);
    p.set_segment_speaker(d[1].id, su).unwrap(); // 锁定
    mark_ready(&p);
    let n = p
        .reassign_speaker_in_chapter(p.chapters().unwrap()[0].id, narrator, lin)
        .unwrap();
    assert_eq!(n, 2, "本章另外两句台词");
    assert_eq!(p.segment(d[1].id).unwrap().character_id, Some(su));
    assert_eq!(p.segment(d[0].id).unwrap().character_id, Some(lin));
    assert!(p.segment(d[0].id).unwrap().speaker_locked);
    assert_eq!(p.segment(d[0].id).unwrap().status, SegmentStatus::Stale);
    // 第二章不受影响，旁白句也不受影响
    assert_eq!(dialogue(&p, 1)[0].character_id, Some(narrator));
    let ch = p.chapters().unwrap()[0].id;
    let narr = p
        .segments(ch, 0, 100)
        .unwrap()
        .into_iter()
        .find(|s| s.kind == SegmentKind::Narration)
        .unwrap();
    assert_eq!(narr.character_id, Some(narrator));
    // 批量改指定句子同样跳过锁定句
    let n = p.set_speaker_for_segments(&[d[0].id, d[2].id], su).unwrap();
    assert_eq!(n, 0, "两句都已锁定");
}

#[test]
fn set_character_voice_stales_lines() {
    let (_d, p) = open();
    let lin = p
        .add_character("林舟", Gender::Male, AgeGroup::Young)
        .unwrap();
    let d = dialogue(&p, 0);
    p.set_segment_speaker(d[0].id, lin).unwrap();
    mark_ready(&p);
    assert_eq!(p.set_character_voice(lin, Some("qwen3:ryan")).unwrap(), 1);
    assert_eq!(p.segment(d[0].id).unwrap().status, SegmentStatus::Stale);
    mark_ready(&p);
    assert_eq!(
        p.set_character_voice(lin, Some("qwen3:ryan")).unwrap(),
        0,
        "没变不动句子"
    );
    assert_eq!(
        p.characters()
            .unwrap()
            .iter()
            .find(|c| c.id == lin)
            .unwrap()
            .voice_id
            .as_deref(),
        Some("qwen3:ryan")
    );
}

#[test]
fn set_segment_emotion_stales() {
    let (_d, p) = open();
    let d = dialogue(&p, 0);
    mark_ready(&p);
    p.set_segment_emotion(d[0].id, Emotion::Angry, 0.9).unwrap();
    let s = p.segment(d[0].id).unwrap();
    assert_eq!(s.emotion, Some(Emotion::Angry));
    assert_eq!(s.status, SegmentStatus::Stale);
    assert!(!s.speaker_locked);
    assert!(p.set_segment_emotion(d[0].id, Emotion::Angry, 1.5).is_err());
    assert!(
        matches!(
            p.set_segment_emotion(999_999, Emotion::Angry, 0.5),
            Err(aw_project::ProjectError::Invalid(_))
        ),
        "不存在的句子报中文 Invalid"
    );
    let ch = p.chapters().unwrap()[0].id;
    let narration = p
        .segments(ch, 0, 100)
        .unwrap()
        .into_iter()
        .find(|s| s.kind != SegmentKind::Dialogue)
        .unwrap();
    assert!(
        matches!(
            p.set_segment_emotion(narration.id, Emotion::Angry, 0.5),
            Err(aw_project::ProjectError::Invalid(_))
        ),
        "旁白固定中性"
    );
    // 同档位的强度微调不置过时
    mark_ready(&p);
    p.set_segment_emotion(d[0].id, Emotion::Angry, 0.95)
        .unwrap();
    assert_eq!(p.segment(d[0].id).unwrap().status, SegmentStatus::Ready);
}

fn no_voices(_: &[VoiceCandidate]) -> Vec<(i64, String)> {
    Vec::new()
}

#[test]
fn apply_creates_characters_and_stales() {
    let (_d, p) = open();
    p.create_casting_job("fake", r#""Book""#).unwrap();
    mark_ready(&p);
    let d = dialogue(&p, 0);
    // 选角任务只应用有草稿的句子
    let drafts: Vec<_> = d[..3]
        .iter()
        .map(|s| aw_project::DraftLine {
            person_id: None,
            segment_id: s.id,
            speaker_name: None,
            emotion: Emotion::Neutral,
            intensity: 0.5,
            confidence: 0.9,
            rule_candidate: None,
            batch_no: 0,
        })
        .collect();
    let ch = d[0].chapter_id;
    let at = aw_project::BatchTarget {
        chapter_id: ch,
        epoch: p.chapter_casting_epoch(ch).unwrap(),
        next_batch: Some(1),
    };
    assert!(p.save_casting_batch(&drafts, &[], at).unwrap());
    let plan = ApplyPlan {
        characters: vec![
            character("林舟", None, Gender::Male),
            character("苏晴", None, Gender::Female),
        ],
        lines: vec![
            line(d[0].id, Some("林舟"), Emotion::Happy),
            line(d[1].id, Some("苏晴"), Emotion::Neutral),
            line(d[2].id, Some("林舟"), Emotion::Sad),
        ],
    };
    let stats = p.apply_casting(&plan, &no_voices).unwrap();
    assert_eq!(stats.created, 2);
    assert_eq!(stats.updated_segments, 3);
    let chars = p.characters().unwrap();
    let lin = chars.iter().find(|c| c.name == "林舟").unwrap();
    assert_eq!(lin.line_count, 2);
    assert_eq!(lin.aliases, vec!["小林舟".to_string()]);
    let s = p.segment(d[0].id).unwrap();
    assert_eq!(s.character_id, Some(lin.id));
    assert_eq!(s.emotion, Some(Emotion::Happy));
    assert!((s.confidence - 0.7).abs() < 1e-6);
    assert_eq!(s.status, SegmentStatus::Stale);
    assert!(!s.speaker_locked, "选角结果不锁定");
    assert!(p.casting_job().unwrap().is_none(), "应用后清掉任务和草稿");
}

#[test]
fn apply_skips_locked() {
    let (_d, p) = open();
    let su = p
        .add_character("苏晴", Gender::Female, AgeGroup::Young)
        .unwrap();
    let d = dialogue(&p, 0);
    p.set_segment_speaker(d[0].id, su).unwrap();
    // 已是多人模式：只看锁定句本身不被改（单人切多人时台词另行全部置过时）
    p.set_narration_mode(aw_project::NarrationMode::Multi)
        .unwrap();
    mark_ready(&p);
    let plan = ApplyPlan {
        characters: vec![character("林舟", None, Gender::Male)],
        lines: vec![line(d[0].id, Some("林舟"), Emotion::Angry)],
    };
    let stats = p.apply_casting(&plan, &no_voices).unwrap();
    assert_eq!(stats.updated_segments, 0);
    assert_eq!(stats.created, 0, "只有锁定句的角色不创建");
    let s = p.segment(d[0].id).unwrap();
    assert_eq!(s.character_id, Some(su));
    assert_eq!(s.emotion, None);
    assert_eq!(s.status, SegmentStatus::Ready);
}

#[test]
fn apply_merges_alias_into_existing() {
    let (_d, p) = open();
    let lin = p
        .add_character("林舟", Gender::Unknown, AgeGroup::Unknown)
        .unwrap();
    let d = dialogue(&p, 0);
    let plan = ApplyPlan {
        characters: vec![character("林舟", Some(lin), Gender::Male)],
        lines: vec![line(d[0].id, Some("林舟"), Emotion::Neutral)],
    };
    let stats = p.apply_casting(&plan, &no_voices).unwrap();
    assert_eq!(stats.created, 0);
    let c = p
        .characters()
        .unwrap()
        .into_iter()
        .find(|c| c.id == lin)
        .unwrap();
    assert_eq!(c.aliases, vec!["小林舟".to_string()]);
    assert_eq!(c.gender, Gender::Male, "未知的性别用 AI 推断补上");
}

#[test]
fn apply_rejected_character_keeps_speaker() {
    let (_d, p) = open();
    let narrator = p.characters().unwrap()[0].id;
    let d = dialogue(&p, 0);
    p.set_segment_emotion(d[0].id, Emotion::Happy, 0.8).unwrap();
    p.set_narration_mode(aw_project::NarrationMode::Multi)
        .unwrap();
    mark_ready(&p);
    let before = p.segment(d[0].id).unwrap();
    let plan = ApplyPlan {
        characters: vec![],
        lines: vec![line(d[0].id, None, Emotion::Sad)],
    };
    p.apply_casting(&plan, &no_voices).unwrap();
    let s = p.segment(d[0].id).unwrap();
    assert_eq!(s.character_id, Some(narrator));
    assert_eq!(s.emotion, before.emotion);
    assert_eq!(s.intensity, before.intensity);
    assert_eq!(s.confidence, 0.0);
    assert_eq!(s.status, SegmentStatus::Ready);
}

#[test]
fn apply_skips_deleted_segments() {
    let (_d, p) = open();
    let plan = ApplyPlan {
        characters: vec![character("林舟", None, Gender::Male)],
        lines: vec![line(999_999, Some("林舟"), Emotion::Sad)],
    };
    assert_eq!(
        p.apply_casting(&plan, &no_voices).unwrap().updated_segments,
        0
    );
}

#[test]
fn apply_assigns_voices_only_unvoiced() {
    let (_d, p) = open();
    let old = p
        .add_character("老角色", Gender::Male, AgeGroup::Adult)
        .unwrap();
    p.set_character_voice(old, Some("qwen3:eric")).unwrap();
    let d = dialogue(&p, 0);
    let plan = ApplyPlan {
        characters: vec![character("林舟", None, Gender::Male)],
        lines: vec![line(d[0].id, Some("林舟"), Emotion::Neutral)],
    };
    let seen = std::cell::RefCell::new(Vec::new());
    let assign = |c: &[VoiceCandidate]| {
        seen.borrow_mut().extend(c.iter().cloned());
        c.iter()
            .filter(|c| c.voice_id.is_none())
            .map(|c| (c.id, "qwen3:ryan".to_string()))
            .collect()
    };
    let stats = p.apply_casting(&plan, &assign).unwrap();
    assert_eq!(stats.voices_assigned, 1);
    let seen = seen.into_inner();
    assert!(seen.iter().all(|c| c.name != "旁白"), "旁白不参与");
    assert!(
        seen.iter()
            .any(|c| c.id == old && c.voice_id.as_deref() == Some("qwen3:eric"))
    );
    let chars = p.characters().unwrap();
    assert_eq!(
        chars
            .iter()
            .find(|c| c.name == "林舟")
            .unwrap()
            .voice_id
            .as_deref(),
        Some("qwen3:ryan")
    );
    assert_eq!(
        chars
            .iter()
            .find(|c| c.id == old)
            .unwrap()
            .voice_id
            .as_deref(),
        Some("qwen3:eric")
    );
}

#[test]
fn edit_text_keeps_lock_and_emotion() {
    let (_d, p) = open();
    let su = p
        .add_character("苏晴", Gender::Female, AgeGroup::Young)
        .unwrap();
    let d = dialogue(&p, 0);
    p.set_segment_speaker(d[0].id, su).unwrap();
    p.set_segment_emotion(d[0].id, Emotion::Sad, 0.9).unwrap();
    p.set_segment_voice_override(d[0].id, Some("qwen3:serena"))
        .unwrap();
    let new = p.update_segment_text(d[0].id, "“走吧走吧。”").unwrap();
    assert_eq!(new.len(), 1);
    let s = &new[0];
    assert_eq!(s.character_id, Some(su));
    assert!(s.speaker_locked, "改文字后仍锁定");
    assert_eq!(s.voice_override.as_deref(), Some("qwen3:serena"));
    assert_eq!(s.emotion, Some(Emotion::Sad));
    assert_eq!(s.intensity, Some(0.9));
    // 之后应用审核不会覆盖锁定句
    let plan = ApplyPlan {
        characters: vec![character("林舟", None, Gender::Male)],
        lines: vec![line(s.id, Some("林舟"), Emotion::Angry)],
    };
    assert_eq!(
        p.apply_casting(&plan, &no_voices).unwrap().updated_segments,
        0
    );
    assert_eq!(p.segment(s.id).unwrap().character_id, Some(su));
}
