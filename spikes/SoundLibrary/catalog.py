# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
"""把 catalog/*.txt 编成 catalog.json。编号按行序固定，只能改描述或在末尾加行，不能插队。

分组行：# 分组|共用标签；环境：名称|描述[|标签]；音效和配乐：名称|秒|描述[|标签]。
"""

import json
from pathlib import Path

HERE = Path(__file__).resolve().parent
KINDS = (("music", "music"), ("ambience", "amb"), ("sfx", "sfx"))
AMBIENCE_SECONDS = 30


def parse(kind: str, prefix: str, text: str) -> list[dict]:
    items, group, shared = [], "", []
    for line in filter(None, map(str.strip, text.splitlines())):
        if line.startswith("#"):
            group, _, tags = line[1:].strip().partition("|")
            shared = tags.split(",") if tags else []
            continue
        fields = line.split("|")
        if kind == "ambience":
            fields.insert(1, str(AMBIENCE_SECONDS))
        name, seconds, prompt, *extra = fields
        own = extra[0].split(",") if extra and extra[0] else []
        item = {"id": f"{prefix}-{len(items) + 1:03}", "kind": kind, "group": group, "name": name,
                "tags": list(dict.fromkeys(own + shared + [group])), "prompt": prompt, "seconds": float(seconds)}
        items.append(item | ({"engine": extra[1]} if len(extra) > 1 else {}))
    return items


def load() -> list[dict]:
    files = [(k, p, HERE / "catalog" / f"{k}.txt") for k, p in KINDS]
    return [item for k, p, path in files if path.exists() for item in parse(k, p, path.read_text())]


if __name__ == "__main__":
    items = load()
    (HERE / "catalog.json").write_text(json.dumps(items, ensure_ascii=False, indent=1) + "\n")
    print({k: sum(i["kind"] == k for i in items) for k, _ in KINDS})
