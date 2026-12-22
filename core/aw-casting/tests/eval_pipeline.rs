// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 两路实验只在测试进程运行。提取读临时角色快照，只有判定完成才发布本批角色与结果。

mod common;

use aw_casting::{parse_lines, parse_roster};
use common::{lines_json, roster_json};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    None,
    Fail,
    Stale,
    Pause,
    Crash,
    RateLimit,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct BatchInput {
    version: u32,
    label: String,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Commit {
    input: BatchInput,
    roster: Vec<String>,
    speakers: Vec<String>,
}

#[derive(Default)]
struct Trace {
    extractions: Vec<usize>,
    early: usize,
    throttled: usize,
}

struct Draft {
    input: BatchInput,
    parent: Vec<String>,
    roster: Vec<String>,
    ready: Instant,
}

async fn extract(input: &BatchInput, parent: &[String]) -> Draft {
    tokio::time::sleep(Duration::from_millis(3)).await;
    let mut roster = parent.to_vec();
    for role in parse_roster(&roster_json(&[&input.label])).unwrap() {
        if !roster.contains(&role.name) {
            roster.push(role.name);
        }
    }
    Draft {
        input: input.clone(),
        parent: parent.to_vec(),
        roster,
        ready: Instant::now(),
    }
}

async fn attribute(draft: &Draft) -> (Vec<String>, Instant) {
    tokio::time::sleep(Duration::from_millis(8)).await;
    let reply = lines_json(&[&draft.roster[0], &draft.input.label]);
    let verdicts = parse_lines(&reply, 2, &draft.roster).unwrap();
    (
        verdicts.into_iter().map(|v| v.speaker).collect(),
        Instant::now(),
    )
}

// 第三批注入故障。游标即已持久化的连续前缀长度，不对乱序结果计数。
async fn replay(
    inputs: &mut [BatchInput],
    log: &mut Vec<Commit>,
    overlap: bool,
    fault: Fault,
) -> Trace {
    let crashed = tokio::sync::Notify::new();
    tokio::select! {
        trace = execute(inputs, log, overlap, fault, &crashed) => {
            assert_ne!(fault, Fault::Crash);
            trace
        }
        _ = crashed.notified() => Trace::default(),
    }
}

async fn execute(
    inputs: &mut [BatchInput],
    log: &mut Vec<Commit>,
    mut overlap: bool,
    fault: Fault,
    crashed: &tokio::sync::Notify,
) -> Trace {
    let valid = log
        .iter()
        .zip(inputs.iter())
        .take_while(|(c, i)| c.input == **i)
        .count();
    log.truncate(valid);
    let mut trace = Trace::default();
    let mut next: Option<Draft> = None;
    while log.len() < inputs.len() {
        let i = log.len();
        let parent = log.last().map_or(&[][..], |c| c.roster.as_slice());
        let draft = match next.take() {
            Some(d) if d.input == inputs[i] && d.parent == parent => d,
            _ => {
                trace.extractions.push(i);
                extract(&inputs[i], parent).await
            }
        };
        let inject = if i == 2 { fault } else { Fault::None };
        let (speakers, done) = if overlap && i + 1 < inputs.len() {
            trace.extractions.push(i + 1);
            let (decision, prepared) =
                tokio::join!(attribute(&draft), extract(&inputs[i + 1], &draft.roster));
            trace.early += usize::from(prepared.ready < decision.1);
            if inject == Fault::RateLimit {
                // 下一批提取返回 429，丢弃推测结果，从下一批开始串行重取。
                overlap = false;
                trace.throttled += 1;
            } else {
                next = Some(prepared);
            }
            decision
        } else {
            attribute(&draft).await
        };
        assert!(done >= draft.ready);
        match inject {
            Fault::Fail => break,
            Fault::Stale => inputs[i].version += 1,
            Fault::Crash => {
                // 模拟进程在提交前退出。上层收到通知即丢弃整个在飞任务。
                crashed.notify_one();
                std::future::pending::<()>().await
            }
            _ => {}
        }
        if inputs[i] != draft.input {
            break;
        }
        log.push(Commit {
            input: draft.input,
            roster: draft.roster,
            speakers,
        });
        if inject == Fault::Pause {
            break;
        }
    }
    trace
}

fn inputs() -> Vec<BatchInput> {
    ["林青", "林雨", "陈言", "周青", "林青", "陈言"]
        .into_iter()
        .map(|s| BatchInput {
            version: 1,
            label: s.into(),
        })
        .collect()
}

#[tokio::test]
async fn sequential_and_overlapped_are_equivalent() {
    let mut reference = vec![];
    for round in 0..3 {
        for parallel in [round % 2 == 1, round % 2 == 0] {
            let mut log = vec![];
            let start = Instant::now();
            let trace = replay(&mut inputs(), &mut log, parallel, Fault::None).await;
            println!(
                "M3 pipeline round={round} lanes={} elapsed_us={} early={}",
                1 + usize::from(parallel),
                start.elapsed().as_micros(),
                trace.early
            );
            assert_eq!(log.len(), 6);
            assert_eq!(trace.extractions, [0, 1, 2, 3, 4, 5]);
            if parallel {
                assert!(trace.early > 0);
            }
            if reference.is_empty() {
                reference = log;
            } else {
                assert_eq!(log, reference);
            }
        }
    }
}

#[tokio::test]
async fn discard_dependents_resume_and_throttle() {
    for fault in [
        Fault::Fail,
        Fault::Stale,
        Fault::Pause,
        Fault::Crash,
        Fault::RateLimit,
    ] {
        let mut plan = inputs();
        let mut log = vec![];
        let trace = replay(&mut plan, &mut log, true, fault).await;
        if fault != Fault::Crash {
            if fault == Fault::RateLimit {
                assert_eq!(trace.throttled, 1);
                assert_eq!(trace.extractions, [0, 1, 2, 3, 3, 4, 5]);
            } else {
                assert_eq!(trace.extractions, [0, 1, 2, 3]);
            }
        }
        let cursor = match fault {
            Fault::RateLimit => 6,
            Fault::Pause => 3,
            _ => 2,
        };
        assert_eq!(log.len(), cursor);
        let saved = serde_json::to_vec(&log).unwrap();
        let mut resumed = serde_json::from_slice(&saved).unwrap();
        let trace = replay(&mut plan, &mut resumed, true, Fault::None).await;
        assert_eq!(trace.extractions, (cursor..6).collect::<Vec<_>>());
        let mut reference = vec![];
        replay(&mut plan, &mut reference, false, Fault::None).await;
        assert_eq!(resumed, reference);
        println!("M3 recovery {fault:?} cursor={cursor} consistent=true");
        if fault == Fault::Pause {
            plan[1].label = "沈安".into();
            let trace = replay(&mut plan, &mut resumed, true, Fault::None).await;
            assert_eq!(trace.extractions, [1, 2, 3, 4, 5]);
            assert!(!resumed[5].roster.contains(&"林雨".to_string()));
        }
    }
}
