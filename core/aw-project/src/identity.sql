-- SPDX-License-Identifier: Apache-2.0
-- Copyright 2026 The Audiowright Authors
ALTER TABLE segment ADD COLUMN text_uid TEXT;
ALTER TABLE segment ADD COLUMN para_uid TEXT;
ALTER TABLE segment ADD COLUMN text_version INTEGER NOT NULL DEFAULT 1;
ALTER TABLE segment ADD COLUMN emotion_locked INTEGER NOT NULL DEFAULT 0;
ALTER TABLE segment ADD COLUMN performance TEXT NOT NULL DEFAULT 'natural';
ALTER TABLE segment ADD COLUMN base_intensity REAL;
ALTER TABLE segment ADD COLUMN speaker_source TEXT NOT NULL DEFAULT 'default';
ALTER TABLE segment ADD COLUMN emotion_source TEXT NOT NULL DEFAULT 'default';
UPDATE segment SET text_uid=lower(hex(randomblob(16))), para_uid=printf('%d/%d',chapter_id,para_idx),
    base_intensity=intensity,
    speaker_source=CASE WHEN speaker_locked THEN 'manual' ELSE 'legacy' END,
    emotion_source=CASE WHEN emotion IS NULL THEN 'default' ELSE 'legacy' END;
CREATE UNIQUE INDEX segment_text_uid ON segment(text_uid);
