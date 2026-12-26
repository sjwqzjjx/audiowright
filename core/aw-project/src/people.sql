-- SPDX-License-Identifier: Apache-2.0
-- Copyright 2026 The Audiowright Authors

-- 全书角色档案。条目不等于工程角色：应用后确有台词的人才连到 character。
CREATE TABLE IF NOT EXISTS casting_person (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    aliases_json TEXT NOT NULL DEFAULT '[]',
    gender TEXT NOT NULL DEFAULT 'unknown',
    age TEXT NOT NULL DEFAULT 'unknown',
    description TEXT NOT NULL DEFAULT '',
    kind TEXT NOT NULL CHECK(kind IN ('person','group','other')),
    source TEXT NOT NULL CHECK(source IN ('ai','project','chapter')),
    mentions INTEGER NOT NULL DEFAULT 0,
    chapter_count INTEGER NOT NULL DEFAULT 0,
    first_chapter INTEGER,
    evidence_segment INTEGER,
    character_id INTEGER REFERENCES character(id) ON DELETE SET NULL,
    -- 并进哪个条目。保留原条目才能拆开。
    merged_into INTEGER REFERENCES casting_person(id) ON DELETE SET NULL,
    -- 用户改过，重新整理时保留。
    locked INTEGER NOT NULL DEFAULT 0,
    -- 用户标记“不是一个人”。
    excluded INTEGER NOT NULL DEFAULT 0,
    -- 用户改的名字、性别年龄还没写进工程角色。
    pending INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS casting_person_character ON casting_person(character_id);
-- 只在指明的章里指这个人的称呼（先有称呼、后有名字）。
CREATE TABLE IF NOT EXISTS casting_person_local (
    person_id INTEGER NOT NULL REFERENCES casting_person(id) ON DELETE CASCADE,
    chapter_id INTEGER NOT NULL REFERENCES chapter(id) ON DELETE CASCADE,
    surface TEXT NOT NULL,
    PRIMARY KEY(chapter_id, surface)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS casting_person_hint (
    from_id INTEGER NOT NULL REFERENCES casting_person(id) ON DELETE CASCADE,
    into_id INTEGER NOT NULL REFERENCES casting_person(id) ON DELETE CASCADE,
    reason TEXT NOT NULL,
    dismissed INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY(from_id, into_id)
) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS casting_dossier (
    id INTEGER PRIMARY KEY CHECK(id=1),
    -- 上次扫描时的朗读范围与各章正文版本；空表示还没建好。
    fingerprint TEXT NOT NULL DEFAULT '',
    -- 每次重新整理加一，避免命中旧应答。
    generation INTEGER NOT NULL DEFAULT 0
);
INSERT OR IGNORE INTO casting_dossier(id) VALUES(1);
-- 判完的章。正文版本和锁定句都没变时，换模型、改档案、升级都不重判。
CREATE TABLE IF NOT EXISTS casting_chapter_done (
    chapter_id INTEGER PRIMARY KEY REFERENCES chapter(id) ON DELETE CASCADE,
    epoch INTEGER NOT NULL,
    locks TEXT NOT NULL
);
