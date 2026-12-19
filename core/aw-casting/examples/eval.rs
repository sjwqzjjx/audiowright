// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 选角评测命令（设计 §3.7）：
//!
//! ```text
//! cargo run -p aw-casting --example eval --release -- --engine openai|rules
//!     [--only en-01] [--runs 1] [--jobs 4] [--effort low] [--no-think] [--verbose]
//!     [--fixtures DIR]
//! ```
//!
//! `openai` 从环境变量读端点：`AW_TEST_LLM_BASE_URL`、`AW_TEST_LLM_MODEL`、`AW_TEST_LLM_API_KEY`
//! （key 可为空）。未设置时提示并正常退出。

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use aw_casting::eval::{
    Fixture, Scoring, load_fixtures, rules_only, run_fixture, score, score_with,
};
use aw_cloud::{LlmEngine, OpenAiCompatEngine, OpenAiConfig, StaticSecrets};
use futures::StreamExt;

/// 一段的预测结果（每行说话人）或失败原因。
type Prediction = Result<Vec<Option<String>>, String>;

struct Args {
    engine: String,
    only: Option<String>,
    runs: usize,
    jobs: usize,
    effort: Option<String>,
    no_think: bool,
    verbose: bool,
    fixtures: PathBuf,
    dump: Option<PathBuf>,
}

/// `--dump`：把每次请求与回应写进目录（排查提示词用）。
struct Dumping {
    inner: Arc<dyn LlmEngine>,
    dir: PathBuf,
    n: std::sync::atomic::AtomicUsize,
}

#[async_trait::async_trait]
impl LlmEngine for Dumping {
    async fn complete_json(
        &self,
        req: aw_cloud::LlmJsonRequest,
    ) -> Result<String, aw_cloud::LlmError> {
        let out = self.inner.complete_json(req.clone()).await;
        let n = self.n.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let text = format!(
            "=== system\n{}\n=== user\n{}\n=== schema\n{}\n=== result\n{:?}\n",
            req.system, req.user, req.schema_json, out
        );
        let _ = std::fs::write(self.dir.join(format!("{n:04}.txt")), text);
        out
    }
}

fn parse_args() -> Result<Args, String> {
    let mut a = Args {
        engine: "rules".into(),
        only: None,
        runs: 1,
        jobs: 4,
        effort: None,
        no_think: false,
        verbose: false,
        fixtures: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../scripts/fixtures/casting"),
        dump: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut value = || it.next().ok_or(format!("{arg} 后面缺少取值"));
        match arg.as_str() {
            "--engine" => a.engine = value()?,
            "--only" => a.only = Some(value()?),
            "--runs" => a.runs = value()?.parse().map_err(|_| "--runs 要是数字")?,
            "--jobs" => a.jobs = value()?.parse().map_err(|_| "--jobs 要是数字")?,
            "--effort" => a.effort = Some(value()?),
            "--fixtures" => a.fixtures = PathBuf::from(value()?),
            "--dump" => a.dump = Some(PathBuf::from(value()?)),
            "--no-think" => a.no_think = true,
            "--verbose" => a.verbose = true,
            other => return Err(format!("不认识的参数：{other}")),
        }
    }
    Ok(a)
}

fn openai_engine(args: &Args) -> Result<Option<Arc<dyn LlmEngine>>, String> {
    let (Ok(base), Ok(model)) = (
        std::env::var("AW_TEST_LLM_BASE_URL"),
        std::env::var("AW_TEST_LLM_MODEL"),
    ) else {
        return Ok(None);
    };
    let key = std::env::var("AW_TEST_LLM_API_KEY").unwrap_or_default();
    let mut cfg = OpenAiConfig::new(base, model);
    cfg.reasoning_effort = args.effort.clone();
    cfg.disable_thinking = args.no_think;
    let secrets = if key.is_empty() {
        StaticSecrets::default()
    } else {
        cfg.api_key_name = Some("eval".into());
        StaticSecrets::new([("eval", key.as_str())])
    };
    OpenAiCompatEngine::new(cfg, Arc::new(secrets))
        .map(|e| Some(Arc::new(e) as Arc<dyn LlmEngine>))
        .map_err(|e| e.to_string())
}

fn report_mismatches(f: &Fixture, pred: &[Option<String>]) {
    for g in f.gold.segments.iter().filter(|g| g.kind == "dialogue") {
        let Some(gold) = &g.speaker else { continue };
        let p = pred.get(g.index).cloned().flatten();
        // 只留这一行的预测，按名字变体口径评分
        let mut only = vec![None; f.lines.len()];
        only[g.index] = p.clone();
        let ok = score_with(f, &only, Scoring::Variant).0 == 1;
        if !ok {
            let text: String = f.lines[g.index].text.chars().take(40).collect();
            println!(
                "    ✗ {}[{}] gold={gold} pred={:?}  {text}",
                f.id, g.index, p
            );
        }
    }
}

#[tokio::main]
async fn main() {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    let fixtures: Vec<Fixture> = match load_fixtures(&args.fixtures) {
        Ok(f) => f
            .into_iter()
            .filter(|f| args.only.as_deref().is_none_or(|o| f.id.starts_with(o)))
            .collect(),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    let engine = match args.engine.as_str() {
        "rules" => None,
        "openai" => match openai_engine(&args) {
            Ok(Some(e)) => Some(e),
            Ok(None) => {
                println!("未设置 AW_TEST_LLM_BASE_URL / AW_TEST_LLM_MODEL，跳过 openai 评测");
                return;
            }
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        },
        other => {
            eprintln!("不支持的引擎：{other}（openai | rules）");
            std::process::exit(2);
        }
    };
    let engine = match (engine, &args.dump) {
        (Some(e), Some(dir)) => {
            let _ = std::fs::create_dir_all(dir);
            Some(Arc::new(Dumping {
                inner: e,
                dir: dir.clone(),
                n: Default::default(),
            }) as Arc<dyn LlmEngine>)
        }
        (e, _) => e,
    };
    let started = Instant::now();
    let (mut hits, mut total, mut failed, mut vhits) = (0u32, 0u32, 0u32, 0u32);
    for run in 0..args.runs {
        let results: Vec<(usize, Prediction)> = futures::stream::iter(fixtures.iter().enumerate())
            .map(|(i, f)| {
                let engine = engine.clone();
                async move {
                    let pred = match &engine {
                        None => Ok(rules_only(f)),
                        Some(e) => run_fixture(e.as_ref(), f).await.map_err(|e| e.to_string()),
                    };
                    (i, pred)
                }
            })
            .buffer_unordered(args.jobs.max(1))
            .collect()
            .await;
        let mut results = results;
        results.sort_by_key(|(i, _)| *i);
        for (i, pred) in results {
            let f = &fixtures[i];
            match pred {
                Ok(pred) => {
                    let (h, t) = score(f, &pred);
                    let (vh, _) = score_with(f, &pred, Scoring::Variant);
                    hits += h;
                    vhits += vh;
                    total += t;
                    println!("run{run} {}  全等 {h}/{t}  变体 {vh}/{t}", f.id);
                    if args.verbose {
                        report_mismatches(f, &pred);
                    }
                }
                Err(e) => {
                    let (_, t) = score(f, &[]);
                    total += t;
                    failed += 1;
                    println!("run{run} {}  失败：{e}", f.id);
                }
            }
        }
    }
    let pct = |h: u32| 100.0 * f64::from(h) / f64::from(total.max(1));
    println!(
        "总计 engine={} 台词说话人准确率：全等 {hits}/{total} = {:.1}%，名字变体 {vhits}/{total} = {:.1}%（失败段 {failed}，用时 {:.0} s）",
        args.engine,
        pct(hits),
        pct(vhits),
        started.elapsed().as_secs_f64()
    );
}
