// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! FFI 层选角：假 LLM 跑完 → 审核 → 应用 → 角色有声音；人工修正与批量改；OpenAI 兼容引擎构造与错误映射。

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use aw_ffi::{
    AgeGroup, CastingDecision, CastingError, CastingEvent, CastingJobState, CastingListener,
    CastingRunner, CastingScope, Emotion, Gender, LibraryVoice, LlmEngine, LlmError,
    LlmJsonRequest, OpenAiCompatConfig, Project, SecretStore, SegmentKind, VoiceAssignOptions,
    VoiceRole, assign_library_voices, openai_compatible_engine, voice_catalog,
};

const NAMES: [&str; 2] = ["林舟", "苏晴"];

/// 第 1 步回两个角色；第 2 步按句序交替判给林舟、苏晴。
struct FakeEngine;

#[async_trait::async_trait]
impl LlmEngine for FakeEngine {
    async fn complete_json(&self, request: LlmJsonRequest) -> Result<String, LlmError> {
        if request.schema_json.contains("\"characters\"") {
            let items: Vec<String> = NAMES
                .iter()
                .map(|n| {
                    format!(r#"{{"name":"{n}","aliases":[],"gender":"male","age":"adult","description":""}}"#)
                })
                .collect();
            return Ok(format!(r#"{{"characters":[{}]}}"#, items.join(",")));
        }
        let n: usize = request
            .schema_json
            .split("\"minItems\":")
            .nth(1)
            .and_then(|s| s.split(',').next())
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let items: Vec<String> = (0..n)
            .map(|i| {
                format!(
                    r#"{{"speaker":"{}","emotion":"happy","intensity":0.8,"confidence":0.9}}"#,
                    NAMES[i % 2]
                )
            })
            .collect();
        Ok(format!(r#"{{"lines":[{}]}}"#, items.join(",")))
    }

    fn parallel(&self) -> u32 {
        2
    }
}

struct Events(Mutex<mpsc::Sender<CastingEvent>>);

impl CastingListener for Events {
    fn on_event(&self, event: CastingEvent) {
        let _ = self.0.lock().expect("锁").send(event);
    }
}

fn make_project(dir: &std::path::Path) -> Arc<Project> {
    project_with_first_speaker(dir, NAMES[0])
}

fn project_with_first_speaker(dir: &std::path::Path, first: &str) -> Arc<Project> {
    let mut text = String::from("第1章 开始\n\n");
    for i in 0..16 {
        text.push_str(&format!(
            "{}说：“第{i}句话。”\n\n",
            if i == 0 { first } else { NAMES[i % 2] }
        ));
    }
    let src = dir.join("书.txt");
    std::fs::write(&src, text).expect("写 TXT");
    let book = aw_import::open_source(&src).expect("打开");
    let dest = dir.join("书.awproj");
    let opts = aw_project::CreateOptions {
        structure: aw_project::Structure::Flat,
        language: None,
    };
    aw_project::create_project(&book, &dest, &opts, &mut |_| {}, &AtomicBool::new(false))
        .expect("建项目");
    Project::open(dest.to_string_lossy().into_owned()).expect("打开项目")
}

fn run_to_review(project: &Arc<Project>) {
    let (tx, rx) = mpsc::channel();
    let runner = CastingRunner::start(
        project.clone(),
        CastingScope::Book,
        Arc::new(FakeEngine),
        "假引擎".into(),
        Arc::new(Events(Mutex::new(tx))),
    )
    .expect("开始选角");
    loop {
        match rx.recv_timeout(Duration::from_secs(30)).expect("等事件") {
            CastingEvent::ReadyForReview { new_characters, .. } => {
                assert_eq!(new_characters, 2);
                break;
            }
            CastingEvent::Progress { .. } => {}
            other => panic!("意外事件 {other:?}"),
        }
    }
    let stats = runner.metrics();
    assert_eq!((stats.roster_requests, stats.line_requests), (1, 1));
    assert!(stats.input_chars > 0 && stats.output_chars > 0);
    drop(runner);
}

#[test]
fn casting_end_to_end() {
    let dir = tempfile::tempdir().expect("临时目录");
    let project = make_project(dir.path());
    run_to_review(&project);

    let job = project.casting_job().expect("任务").expect("有任务");
    assert_eq!(job.state, CastingJobState::PendingReview);
    assert_eq!(job.engine_label, "假引擎");
    let busy = CastingRunner::start(
        project.clone(),
        CastingScope::Book,
        Arc::new(FakeEngine),
        "假引擎".into(),
        Arc::new(Events(Mutex::new(mpsc::channel().0))),
    );
    assert!(
        matches!(busy, Err(CastingError::Busy { .. })),
        "同书同时只能有一个任务"
    );

    let review = project.casting_review().expect("审核");
    let names: Vec<&str> = review.characters.iter().map(|c| c.name.as_str()).collect();
    assert!(names.contains(&"林舟") && names.contains(&"苏晴"));
    assert!(review.characters.iter().all(|c| c.line_count == 8));

    let result = project
        .apply_casting(
            CastingDecision {
                rejected_characters: vec![],
                accepted_merges: vec![],
                added_characters: vec![],
            },
            VoiceAssignOptions {
                narrator_voice_id: None,
                local_only: false,
            },
        )
        .expect("应用");
    assert_eq!(result.created_characters, 2);
    assert_eq!(result.updated_segments, 16);
    assert!(
        project.casting_job().expect("任务").is_none(),
        "应用后任务清空"
    );

    let chars = project.characters().expect("角色");
    assert!(chars[0].is_narrator);
    let cast: Vec<_> = chars.iter().filter(|c| !c.is_narrator).collect();
    assert_eq!(cast.len(), 2);
    assert!(
        cast.iter()
            .all(|c| c.voice_id.is_some() && c.line_count == 8)
    );
    let catalog = voice_catalog();
    assert!(
        cast.iter()
            .all(|c| catalog.iter().any(|v| Some(&v.id) == c.voice_id.as_ref()))
    );

    let chapter = project.chapters().expect("章")[0].id;
    let segs = project.segments(chapter, 0, 100).expect("句子");
    let dialogue: Vec<_> = segs
        .iter()
        .filter(|s| s.kind == SegmentKind::Dialogue)
        .collect();
    assert_eq!(dialogue.len(), 16);
    assert!(
        dialogue
            .iter()
            .all(|s| s.emotion == Some(Emotion::Happy) && s.character_id.is_some())
    );
    assert!(dialogue.iter().all(|s| !s.speaker_locked));

    // 人工修正：改一句说话人并锁定。
    let (lin, su) = (
        cast.iter().find(|c| c.name == "林舟").unwrap().id,
        cast.iter().find(|c| c.name == "苏晴").unwrap().id,
    );
    let first = dialogue[0];
    assert_eq!(first.character_id, Some(lin));
    assert_eq!(
        project.set_segment_speaker(first.id, su).expect("改说话人"),
        1
    );
    assert!(project.segment(first.id).expect("句").speaker_locked);

    // 批量改：规则候选同为“林舟”的台词都改成苏晴（锁定的那句跳过）。
    assert_eq!(
        project
            .segment_rule_candidate(dialogue[2].id)
            .expect("候选")
            .as_deref(),
        Some("林舟")
    );
    assert_eq!(
        project
            .assign_rule_pattern_in_chapter(chapter, "林舟".into(), su)
            .expect("批量改"),
        7
    );
    // 原判给苏晴的 8 句选角时没锁定，整章改回林舟；锁定的 8 句跳过。
    assert_eq!(
        project
            .reassign_speaker_in_chapter(chapter, su, lin)
            .expect("整章改"),
        8
    );

    project
        .set_segment_emotion(dialogue[1].id, Emotion::Sad, 0.3)
        .expect("改情绪");
    assert_eq!(
        project.segment(dialogue[1].id).expect("句").emotion,
        Some(Emotion::Sad)
    );
    assert!(
        project
            .set_segment_emotion(dialogue[1].id, Emotion::Sad, 1.5)
            .is_err()
    );
}

#[test]
fn discard_clears_job() {
    let dir = tempfile::tempdir().expect("临时目录");
    let project = make_project(dir.path());
    run_to_review(&project);
    project.discard_casting().expect("放弃");
    assert!(project.casting_job().expect("任务").is_none());
    let err = project.apply_casting(
        CastingDecision {
            rejected_characters: vec![],
            accepted_merges: vec![],
            added_characters: vec![],
        },
        VoiceAssignOptions {
            narrator_voice_id: None,
            local_only: true,
        },
    );
    assert!(matches!(err, Err(CastingError::NotReviewable { .. })));
}

#[test]
fn confident_conflict_is_reviewable_and_correction_locks_only_that_quote() {
    let dir = tempfile::tempdir().unwrap();
    let project = project_with_first_speaker(dir.path(), "苏晴");
    run_to_review(&project);
    let issues = project.casting_risks().unwrap();
    let issue = &issues[0];
    assert!(issue.reason.contains("标签冲突"));
    assert_eq!(issue.speaker.as_deref(), Some("林舟"));
    assert_eq!(issue.suggestion.as_deref(), Some("苏晴"));
    assert!(issue.before.contains("苏晴") && !issue.after.is_empty());
    let fixes = issue
        .segment_ids
        .iter()
        .map(|id| (*id, "苏晴".to_string()))
        .collect();
    project
        .apply_reviewed_casting(
            CastingDecision {
                rejected_characters: vec![],
                accepted_merges: vec![],
                added_characters: vec![],
            },
            VoiceAssignOptions {
                narrator_voice_id: None,
                local_only: true,
            },
            fixes,
        )
        .unwrap();
    let su = project
        .characters()
        .unwrap()
        .into_iter()
        .find(|c| c.name == "苏晴")
        .unwrap();
    let segments = project.segments(issue.chapter_id, 0, 100).unwrap();
    for seg in segments {
        assert_eq!(seg.speaker_locked, issue.segment_ids.contains(&seg.id));
        if seg.speaker_locked {
            assert_eq!(seg.character_id, Some(su.id));
        }
    }
    assert!(project.casting_risks().unwrap().is_empty());
}

struct NoSecrets;

impl SecretStore for NoSecrets {
    fn get_secret(&self, _name: String) -> Option<String> {
        None
    }
}

fn config(base_url: &str, model: &str) -> OpenAiCompatConfig {
    OpenAiCompatConfig {
        base_url: base_url.into(),
        model: model.into(),
        api_key_name: Some("test.key".into()),
        timeout_ms: 1_000,
        reasoning_effort: None,
        disable_thinking: false,
        parallel: 1,
    }
}

#[tokio::test]
async fn openai_engine_constructs_and_maps_errors() {
    assert!(matches!(
        openai_compatible_engine(config("http://127.0.0.1:9/v1", ""), Arc::new(NoSecrets)),
        Err(LlmError::Other { .. })
    ));
    let engine =
        openai_compatible_engine(config("http://127.0.0.1:9/v1", "m"), Arc::new(NoSecrets))
            .expect("构造");
    let req = LlmJsonRequest {
        system: "s".into(),
        user: "u".into(),
        schema_name: "x".into(),
        schema_json: "{}".into(),
        max_tokens: 16,
        temperature: 0.0,
        seed: None,
        quick: false,
    };
    let err = engine.complete_json(req).await.expect_err("没有 key");
    assert!(matches!(err, LlmError::Auth { .. }), "{err:?}");
}

fn library_voice(id: &str) -> LibraryVoice {
    LibraryVoice {
        id: id.into(),
        gender: Gender::Unknown,
        age: AgeGroup::Unknown,
        native: true,
        off_role: false,
        similar: vec![],
    }
}

/// 应用后各角色的声音。
fn clone_voices(voices: &[&str], preferred: &[(&str, &str)]) -> HashMap<String, Option<String>> {
    let dir = tempfile::tempdir().unwrap();
    let project = make_project(dir.path());
    run_to_review(&project);
    project
        .apply_clone_review(
            CastingDecision {
                rejected_characters: vec![],
                accepted_merges: vec![],
                added_characters: vec![],
            },
            HashMap::new(),
            project.review_version().unwrap(),
            voices.iter().map(|v| library_voice(v)).collect(),
            preferred
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        )
        .unwrap();
    project
        .characters()
        .unwrap()
        .into_iter()
        .filter(|c| !c.is_narrator)
        .map(|c| (c.name, c.voice_id))
        .collect()
}

#[test]
fn clone_review_uses_auditioned_voices_and_spreads_the_rest() {
    let pool = ["clone:a", "clone:b"];
    let got = clone_voices(&pool, &[(NAMES[0], "clone:b"), (NAMES[1], "clone:a")]);
    assert_eq!(got[NAMES[0]].as_deref(), Some("clone:b"));
    assert_eq!(got[NAMES[1]].as_deref(), Some("clone:a"));

    // 只听过一个：另一个避开它已占用的声音。
    let got = clone_voices(&pool, &[(NAMES[1], "clone:a")]);
    assert_eq!(got[NAMES[1]].as_deref(), Some("clone:a"));
    assert_eq!(got[NAMES[0]].as_deref(), Some("clone:b"));

    // 听过的声音已经不可用：改用仍可用的，不写入失效编号。
    let got = clone_voices(&pool, &[(NAMES[0], "clone:gone")]);
    let used: std::collections::HashSet<_> = got.values().flatten().map(String::as_str).collect();
    assert_eq!(used, pool.into_iter().collect());

    assert!(clone_voices(&[], &[]).values().all(Option::is_none));
}

#[test]
fn audition_assignment_matches_gender_and_ignores_non_clones() {
    let role = |name: &str, gender| VoiceRole {
        name: name.into(),
        gender,
        age: AgeGroup::Adult,
        line_count: 5,
        voice_id: None,
    };
    let voice = |id: &str, gender| LibraryVoice {
        gender,
        ..library_voice(id)
    };
    let got = assign_library_voices(
        vec![role("她", Gender::Female), role("他", Gender::Male)],
        vec![
            voice("qwen3:serena", Gender::Female),
            voice("clone:m", Gender::Male),
            voice("clone:f", Gender::Female),
        ],
        None,
    );
    assert_eq!(got["她"], "clone:f");
    assert_eq!(got["他"], "clone:m");
}
