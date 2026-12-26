// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 判台词之前先认识全书人物。档案已建好、正文和朗读范围都没变时直接用；
//! 全书只有一批台词的短书不建。

use aw_project::ProjectError;
use aw_text::Lang;
use tokio::sync::mpsc;

use super::Worker;
use super::schedule::Pass;
use crate::dossier::build::Build;
use crate::dossier::sync::sync;
use crate::job::cache::{BatchCache, digest};
use crate::job::{CastingEvent, Command};
use crate::step::StepError;

/// 整理用的提示词或校验规则变了，中断后不再用旧应答。已建好的档案不受影响。
fn version() -> String {
    digest([
        include_str!("../../dossier/ask.rs"),
        include_str!("../../dossier/scan.rs"),
    ])
}

impl Worker {
    /// 返回 `Some` 表示已暂停、取消或停止。
    pub(super) async fn know_people(
        &self,
        rx: &mut mpsc::UnboundedReceiver<Command>,
        lang: Lang,
        scope: &[i64],
        estimate: &impl Fn(&i64) -> usize,
    ) -> Result<Option<Pass>, ProjectError> {
        let rows = self.project.dossier_chapters()?;
        // 范围里没朗读的章也看，否则那一章的人都认不出
        let rows: Vec<_> = rows
            .into_iter()
            .filter(|(id, narrate, _)| *narrate || scope.contains(id))
            .collect();
        let chapters: Vec<i64> = rows.iter().map(|r| r.0).collect();
        let (known, generation) = self.project.dossier_state()?;
        let short = chapters.iter().map(estimate).sum::<usize>() <= 1;
        // 范围变了只重新扫描，已有条目不重发
        let seen: Vec<_> = rows.iter().map(|(id, _, epoch)| (*id, *epoch)).collect();
        let fingerprint = digest(&seen);
        if short || known == fingerprint {
            sync(&self.project, aw_project::PersonSource::Project)?;
            return Ok(None);
        }
        let key = digest((version(), &self.plan.model, generation));
        let build = Build {
            project: &self.project,
            lang,
            chapters: &chapters,
            fingerprint,
            cache: BatchCache {
                project: &self.project,
                input: &key,
            },
            send: async |req| Ok(self.engine.complete_json(req).await?),
            progress: &|done, total, people| {
                self.listener.on_event(CastingEvent::Dossier {
                    done,
                    total,
                    people,
                });
            },
        };
        let result = tokio::select! {
            biased;
            cmd = rx.recv() => Err(cmd),
            result = build.run() => Ok(result),
        };
        match result {
            Err(cmd) => {
                self.command(cmd)?;
                Ok(Some(Pass::Stopped))
            }
            Ok(Ok(())) => Ok(None),
            Ok(Err(StepError::Project(e))) => Err(e),
            Ok(Err(e)) => {
                self.pause_with(&format!("认识全书人物时中断：{e}"));
                Ok(Some(Pass::Stopped))
            }
        }
    }
}
