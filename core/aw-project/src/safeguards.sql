-- SPDX-License-Identifier: Apache-2.0
-- Copyright 2026 The Audiowright Authors
-- 删除后复用同一行号也不能接收旧的渲染结果。仅在删除时推进下限。
CREATE TABLE IF NOT EXISTS revision_floor (id INTEGER PRIMARY KEY CHECK(id=1), value INTEGER NOT NULL);
INSERT OR IGNORE INTO revision_floor VALUES(1,0);
CREATE TRIGGER IF NOT EXISTS remember_deleted_rev BEFORE DELETE ON segment
BEGIN
    UPDATE revision_floor SET value=old.rev WHERE value<old.rev;
END;
-- 另一窗口丢弃并重建草稿时，即使正文没变也不能提交旧的审核决定。
CREATE TABLE IF NOT EXISTS review_state (id INTEGER PRIMARY KEY CHECK(id=1), version INTEGER NOT NULL);
INSERT OR IGNORE INTO review_state VALUES(1,0);
CREATE TRIGGER IF NOT EXISTS review_started AFTER INSERT ON casting_job
BEGIN
    UPDATE review_state SET version=version+1;
END;
CREATE TRIGGER IF NOT EXISTS review_changed AFTER UPDATE ON casting_job
BEGIN
    UPDATE review_state SET version=version+1;
END;

-- 独立于可撤销的编辑历史。只保存渲染摘要和核账所需的数字，不保存文本或服务配置。
CREATE TABLE IF NOT EXISTS cloud_charge (
    id TEXT PRIMARY KEY NOT NULL DEFAULT (lower(hex(randomblob(16)))),
    book_id INTEGER NOT NULL REFERENCES book(id),
    render_key TEXT NOT NULL,
    chars INTEGER NOT NULL CHECK(chars >= 0),
    micro INTEGER NOT NULL CHECK(micro >= 0),
    created_at INTEGER NOT NULL DEFAULT (unixepoch()),
    state TEXT NOT NULL DEFAULT 'active' CHECK(state IN ('active','unknown','charged')),
    UNIQUE(book_id, render_key)
);
