-- SPDX-License-Identifier: Apache-2.0
-- Copyright 2026 The Audiowright Authors
CREATE TABLE IF NOT EXISTS edit_state (id INTEGER PRIMARY KEY CHECK(id=1), revision INTEGER NOT NULL);
INSERT OR IGNORE INTO edit_state(id,revision) VALUES(1,0);
CREATE TABLE IF NOT EXISTS edit_log (id INTEGER PRIMARY KEY AUTOINCREMENT,label TEXT NOT NULL,undone INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS edit_delta (
    id INTEGER PRIMARY KEY, edit_id INTEGER NOT NULL REFERENCES edit_log(id) ON DELETE CASCADE,
    entity TEXT NOT NULL, row_id INTEGER NOT NULL, prior TEXT, subsequent TEXT
);
CREATE INDEX IF NOT EXISTS delta_by_op ON edit_delta(edit_id,id);
CREATE TABLE IF NOT EXISTS history_audio (
    edit_id INTEGER NOT NULL REFERENCES edit_log(id) ON DELETE CASCADE, cache_key TEXT NOT NULL,
    PRIMARY KEY(edit_id,cache_key)
);
CREATE TABLE IF NOT EXISTS scene (
    id INTEGER PRIMARY KEY, chapter_id INTEGER NOT NULL REFERENCES chapter(id),
    start_uid TEXT NOT NULL UNIQUE, place TEXT NOT NULL DEFAULT '', moment TEXT NOT NULL DEFAULT '',
    people TEXT NOT NULL DEFAULT '', locked INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS anchor (
    id INTEGER PRIMARY KEY, chapter_id INTEGER NOT NULL REFERENCES chapter(id),
    name TEXT NOT NULL, start_uid TEXT NOT NULL, end_uid TEXT NOT NULL,
    start_offset INTEGER, end_offset INTEGER, degraded INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS voice_rule (
    id INTEGER PRIMARY KEY, character_id INTEGER NOT NULL REFERENCES character(id),
    term TEXT NOT NULL, reading TEXT NOT NULL, UNIQUE(character_id,term)
);
