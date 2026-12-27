# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
from collections import Counter

import pytest

import catalog

ITEMS = catalog.load()
COUNTS = {"music": 300, "ambience": 300, "sfx": 400}
# App 自动建议用的事件名（SoundEvents.swift），素材靠标签命中。
EVENTS = {"music": ["紧张", "舒缓"], "sfx": ["敲门", "开门", "关门", "脚步", "玻璃", "雷声"], "ambience": ["雨声"]}


@pytest.mark.parametrize("kind", COUNTS)
def test_counts(kind):
    assert sum(i["kind"] == kind for i in ITEMS) == COUNTS[kind]


@pytest.mark.parametrize("field", ["id", "name", "prompt"])
def test_unique(field):
    assert [k for k, n in Counter(i[field] for i in ITEMS).items() if n > 1] == []


def test_seconds_within_model_limits():
    assert all(0 < i["seconds"] <= (30 if i["kind"] != "music" else 120) for i in ITEMS)


@pytest.mark.parametrize("kind,event", [(k, e) for k, events in EVENTS.items() for e in events])
def test_every_suggested_event_has_choices(kind, event):
    assert sum(i["kind"] == kind and event in i["tags"] for i in ITEMS) >= 3
