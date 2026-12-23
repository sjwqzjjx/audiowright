#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
"""只复制发布构建用的检出文件。并行开发时可显式纳入未跟踪的源文件。"""

import argparse
from pathlib import Path
import shutil
import subprocess

root = Path(__file__).resolve().parents[1]
parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("destination", type=Path)
parser.add_argument("--working-tree", action="store_true", help="包含未提交改动和新增源码")
args = parser.parse_args()
dest = args.destination.resolve()
if dest == root or root in dest.parents:
    parser.error("请使用仓库以外的新目录")
dest.mkdir(parents=True, exist_ok=False)
paths = ["app", "core", "scripts", "third_party", "release", ".github", "LICENSE", "NOTICE",
         ".gitignore", "spikes/music/embed-generation.sh"]
if args.working_tree:
    # 忽略目录、凭据、二进制和用户内容绝不作为新增源码带入。
    names = subprocess.check_output(["git", "ls-files", "-z", "--cached", "--others",
                                    "--exclude-standard", "--", *paths], cwd=root)
    tracked = set(subprocess.check_output(["git", "ls-files", "-z", "--", *paths], cwd=root).split(b"\0"))
    for raw in sorted(set(names.split(b"\0")) - {b""}):
        name = Path(raw.decode())
        src = root / name
        if raw not in tracked and name.suffix not in {".rs", ".swift", ".sql", ".toml", ".sh", ".py",
                                                     ".md", ".yml", ".json", ".lock", ".sha256", ".tsv", ".txt",
                                                     ".entitlements", ".resolved", ".env", ".png", ".csv"}:
            continue
        if src.is_symlink() or not src.is_file() or root not in src.resolve().parents:
            continue
        if any(x.startswith(".env") or x.endswith((".awproj", ".awvoice", ".key", ".pem", ".p12")) for x in name.parts):
            continue
        (dest / name).parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(src, dest / name)
else:
    # 默认使用已提交的内容，不从本机补齐任何缺失文件。
    paths = subprocess.check_output(["git", "ls-tree", "--name-only", "HEAD", "--", *paths],
                                    cwd=root, text=True).splitlines()
    with subprocess.Popen(["git", "archive", "HEAD", "--", *paths], cwd=root, stdout=subprocess.PIPE) as archive:
        subprocess.run(["tar", "-xf", "-", "-C", dest], stdin=archive.stdout, check=True)
        if archive.wait():
            raise SystemExit("检出失败")
embed = Path("spikes/music/embed-generation.sh")
if str(embed) in (dest / "app/project.yml").read_text() and not (dest / embed).is_file():
    raise SystemExit(f"检出缺少 app/project.yml 引用的 {embed}")
print(dest)
