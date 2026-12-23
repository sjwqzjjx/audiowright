#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
"""核对可选生成工具的摘要和最低系统版本。

verify 组名 目录 最低系统 [--strict]：退出码 0 可嵌入，3 来源不明，4 最低系统过高。
record 组名 目录：把已审核二进制的摘要登记到 release/optional-tools.json。
"""

import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys

LOCK = Path(__file__).resolve().parents[1] / "release/optional-tools.json"


def minos(path):
    text = subprocess.check_output(["xcrun", "vtool", "-show-build", str(path)], text=True)
    match = re.search(r"minos (\d+(?:\.\d+)*)", text)
    if not match:
        raise ValueError(f"{path.name} 没有最低系统版本")
    return match.group(1)


def version(text):
    parts = [int(x) for x in text.split(".")]
    return parts + [0] * (3 - len(parts))


def files(group, folder):
    names = {"ace": ["ace-lm", "ace-synth"], "sfx": ["sfx-spike"]}[group]
    paths = [folder / name for name in names]
    if group == "ace":
        paths += sorted(folder.glob("libggml*.1.dylib"))
    return paths


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["verify", "record"])
    parser.add_argument("group", choices=["ace", "sfx"])
    parser.add_argument("folder", type=Path)
    parser.add_argument("target", nargs="?", default="14.0")
    parser.add_argument("--lock", type=Path, default=LOCK)
    args = parser.parse_args()
    table = json.loads(args.lock.read_text())
    paths = files(args.group, args.folder)
    if args.action == "record":
        entry = {p.name: {"sha256": digest(p), "minos": minos(p)} for p in paths}
        table = {**table, args.group: {**table[args.group], "files": entry}}
        args.lock.write_text(json.dumps(table, ensure_ascii=False, indent=2) + "\n")
        return
    known = table[args.group]["files"]
    # 文件集合也要一致，多出或缺少动态库都算来源不明。
    if {p.name for p in paths} != set(known) or any(digest(p) != known[p.name]["sha256"] for p in paths):
        print(f"{args.group}：文件或摘要未登记在 release/optional-tools.json")
        sys.exit(3)
    high = [f"{p.name}（{minos(p)}）" for p in paths if version(minos(p)) > version(args.target)]
    if high:
        print(f"{args.group}：最低系统高于 App 声明的 {args.target}：" + "、".join(high))
        sys.exit(4)


if __name__ == "__main__":
    main()
