// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

//! 成品与句子分离：改字、切换版本或撤销后，同一个 WAV 仍有它合成时的参数。

use rusqlite::{OptionalExtension, params};

use crate::schema::{seed_from_sql, seed_to_sql};
use crate::{CLOUD_PROFILE_VOLC, Project, ProjectError};

// 与 Swift 的 ModelID.rawValue 一致。不同仓库的快照修订不能互用。
const CUSTOM_HIGH: &str = "qwen3-tts-1.7b-customvoice-8bit";
const CUSTOM_LOW: &str = "qwen3-tts-0.6b-customvoice-8bit";
const BASE_HIGH: &str = "qwen3-tts-1.7b-base-8bit";
const BASE_LOW: &str = "qwen3-tts-0.6b-base-8bit";

fn model_name(profile: &str) -> &str {
    profile.split_once('@').map_or(profile, |(id, _)| id)
}

/// 两个档位是否需要当成不同的成品。旧成品只有裸模型名，模型目录读不到时目标也只有裸名，
/// 任一侧缺快照就只比较模型名，不能把“不知道”当成“变了”。
pub(crate) fn same_profile(recorded: &str, target: &str) -> bool {
    model_name(recorded) == model_name(target)
        && (!recorded.contains('@') || !target.contains('@') || recorded == target)
}

/// 旧调用方未单独指定克隆档位时，沿用预设音色的模型大小。
pub fn clone_profile_for(profile: &str) -> &str {
    match model_name(profile) {
        CUSTOM_HIGH => BASE_HIGH,
        CUSTOM_LOW => BASE_LOW,
        _ => profile,
    }
}

/// 预览与执行切换时都按模型系列隔离，允许带快照版本。
pub fn is_clone_profile(profile: &str) -> bool {
    matches!(model_name(profile), BASE_HIGH | BASE_LOW)
}

fn fallback_for(profile: &str) -> Option<&'static str> {
    match model_name(profile) {
        CUSTOM_HIGH => Some(CUSTOM_LOW),
        BASE_HIGH => Some(BASE_LOW),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenderManifest {
    pub render_key: String,
    pub key_version: u32,
    pub voice_id: String,
    pub voice_revision: u32,
    pub reference_fingerprint: Option<String>,
    pub model_profile: String,
    pub model_id: String,
    pub engine: String,
    pub language: String,
    pub seed: u64,
    pub style: Option<String>,
}

impl RenderManifest {
    pub fn model_version(&self) -> &str {
        self.model_id
            .split_once('@')
            .map_or(&self.model_id, |(_, version)| version)
    }

    pub fn degraded(&self) -> bool {
        fallback_for(&self.model_profile) == Some(model_name(&self.model_id))
    }
}

// 兼容旧成品的裸模型名。快照更新本身不算降级，旧快照的回落仍可升级到新快照。
const DEGRADED: &str = "status = 'Ready' AND render_key IS NOT NULL
    AND substr(model_profile, 1, instr(model_profile || '@', '@') - 1) = ?1
    AND substr(model_id, 1, instr(model_id || '@', '@') - 1) = ?2";

impl Project {
    /// 一个请求可供多句共用。文件写入成功后先记清单，再发布各句的就绪状态。
    pub fn save_render_manifest(&self, m: &RenderManifest) -> Result<(), ProjectError> {
        let mut stmt = self.conn.prepare_cached(
            "INSERT OR REPLACE INTO render_manifest
             (render_key, key_version, voice_id, voice_revision, reference_fingerprint,
              model_profile, model_id, engine, language, seed, style)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        )?;
        stmt.execute(params![
            m.render_key,
            m.key_version,
            m.voice_id,
            m.voice_revision,
            m.reference_fingerprint,
            m.model_profile,
            m.model_id,
            m.engine,
            m.language,
            seed_to_sql(m.seed),
            m.style,
        ])?;
        Ok(())
    }

    /// 文件写完到清单入库之间可能中断。本机新请求只接受已确认由指定模型合成的文件。
    pub fn has_manifest(
        &self,
        key: &str,
        profile: &str,
        model_id: &str,
    ) -> Result<bool, ProjectError> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT 1 FROM render_manifest
             WHERE render_key = ?1 AND model_profile = ?2 AND model_id = ?3",
            )?
            .exists(params![key, profile, model_id])?)
    }

    /// 只返回当前就绪成品。旧工程、停顿、过时或不存在的句子没有清单。
    pub fn render_manifest(&self, segment_id: i64) -> Result<Option<RenderManifest>, ProjectError> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT m.render_key, m.key_version, m.voice_id, m.voice_revision, m.reference_fingerprint,
                    m.model_profile, m.model_id, m.engine, m.language, m.seed, m.style
             FROM segment s JOIN render_manifest m USING(render_key)
             WHERE s.id = ?1 AND s.status = 'Ready'",
        )?;
        let manifest = stmt
            .query_row([segment_id], |r| {
                Ok(RenderManifest {
                    render_key: r.get(0)?,
                    key_version: r.get(1)?,
                    voice_id: r.get(2)?,
                    voice_revision: r.get(3)?,
                    reference_fingerprint: r.get(4)?,
                    model_profile: r.get(5)?,
                    model_id: r.get(6)?,
                    engine: r.get(7)?,
                    language: r.get(8)?,
                    seed: seed_from_sql(r.get(9)?),
                    style: r.get(10)?,
                })
            })
            .optional()?;
        Ok(manifest)
    }

    /// 普通换档只处理本系列，避免改预设音色档位时重做克隆或云端句。保留成品时跳过此操作。
    /// 只比较模型名：快照变化不在这里作废成品，由用户看到提示后自己决定（见 `outdated_count`）。
    /// v4 之前没记档位的句子按实际模型比较，两样都没有时无从判断，保留。
    pub fn mark_stale_unless_profile(&self, model_profile: &str) -> Result<u32, ProjectError> {
        let n = self.conn.execute(
            "UPDATE segment SET status = 'Stale', rev = rev + 1
             WHERE id IN (SELECT id FROM (
                SELECT id, substr(p, 1, instr(p || '@', '@') - 1) AS name FROM (
                    SELECT id, coalesce(model_profile, model_id) AS p FROM segment
                    WHERE status = 'Ready' AND render_key IS NOT NULL))
                WHERE name NOT IN (?1, ?2) AND (name IN (?4, ?5)) = ?3)",
            params![
                model_name(model_profile),
                CLOUD_PROFILE_VOLC,
                is_clone_profile(model_profile),
                BASE_HIGH,
                BASE_LOW
            ],
        )?;
        Ok(u32::try_from(n).unwrap_or(u32::MAX))
    }

    /// 模型相同、快照确定不同的就绪句数（只算朗读的章）。只用于提示，不改状态。
    pub fn outdated_count(&self, model_profile: &str) -> Result<u32, ProjectError> {
        if !model_profile.contains('@') {
            return Ok(0);
        }
        Ok(self.conn.query_row(
            "SELECT count(*) FROM segment s JOIN chapter c ON c.id = s.chapter_id
             WHERE s.status = 'Ready' AND s.render_key IS NOT NULL AND c.narrate
             AND instr(s.model_profile, '@') > 0 AND s.model_profile <> ?1
             AND substr(s.model_profile, 1, instr(s.model_profile, '@') - 1) = ?2",
            params![model_profile, model_name(model_profile)],
            |r| r.get(0),
        )?)
    }

    /// 句子合成时记录的目标档位。没有清单的旧成品靠它复核。
    pub fn recorded_profile(&self, segment_id: i64) -> Result<Option<String>, ProjectError> {
        Ok(self
            .conn
            .prepare_cached("SELECT model_profile FROM segment WHERE id = ?1")?
            .query_row([segment_id], |r| r.get(0))
            .optional()?
            .flatten())
    }

    /// 仅把实际降档的本机句送入优先队列，避免整章入队误触发别的合成。
    pub fn degraded_ids(&self, model_profile: &str) -> Result<Vec<i64>, ProjectError> {
        let Some(low) = fallback_for(model_profile) else {
            return Ok(Vec::new());
        };
        let mut stmt = self.conn.prepare(&format!(
            "SELECT id FROM segment WHERE {DEGRADED} ORDER BY id"
        ))?;
        Ok(stmt
            .query_map(params![model_name(model_profile), low], |r| r.get(0))?
            .collect::<Result<_, _>>()?)
    }

    pub fn degraded_count(&self, model_profile: &str) -> Result<u32, ProjectError> {
        let Some(low) = fallback_for(model_profile) else {
            return Ok(0);
        };
        Ok(self.conn.query_row(
            &format!("SELECT count(*) FROM segment WHERE {DEGRADED}"),
            params![model_name(model_profile), low],
            |r| r.get(0),
        )?)
    }

    /// 只在用户明确要求升级时调用。正常选择低档合成的句子不参与。
    pub fn mark_degraded_stale(&self, model_profile: &str) -> Result<u32, ProjectError> {
        let Some(low) = fallback_for(model_profile) else {
            return Ok(0);
        };
        let n = self.conn.execute(
            &format!("UPDATE segment SET status = 'Stale', rev = rev + 1 WHERE {DEGRADED}"),
            params![model_name(model_profile), low],
        )?;
        Ok(u32::try_from(n).unwrap_or(u32::MAX))
    }
}
