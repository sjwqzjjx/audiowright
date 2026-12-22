-- SPDX-License-Identifier: Apache-2.0
-- Copyright 2026 The Audiowright Authors

-- 跨任务只保留通过本地校验的应答和摘要，不存提示词、正文或凭据。
CREATE TABLE IF NOT EXISTS casting_result_cache (
    stage TEXT NOT NULL,
    signature TEXT NOT NULL,
    response TEXT NOT NULL,
    checksum TEXT NOT NULL,
    saved_at INTEGER NOT NULL,
    PRIMARY KEY(stage, signature)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS casting_cache_age ON casting_result_cache(saved_at);

-- 仅当前任务的连续成功前缀。批号是章内位置，不能单独作为复用依据。
CREATE TABLE IF NOT EXISTS casting_batch_plan (
    ordinal INTEGER PRIMARY KEY,
    chapter_id INTEGER NOT NULL REFERENCES chapter(id) ON DELETE CASCADE,
    batch_no INTEGER NOT NULL,
    signature TEXT NOT NULL,
    resume_json TEXT NOT NULL,
    UNIQUE(chapter_id, batch_no)
);
