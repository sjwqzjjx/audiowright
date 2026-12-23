#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
"""从明确指定的已审核模型快照生成下载清单。不查找本机模型，不下载文件。"""

import hashlib
import json
from pathlib import Path
import re
import sys


def manifest(snapshot):
    repo = snapshot.parent.parent
    parts = repo.name.split("--")
    if (snapshot.parent.name != "snapshots" or len(parts) != 3 or parts[0] != "models"
            or not re.fullmatch("[0-9a-f]{40}", snapshot.name)):
        raise ValueError("请指定 models--组织--仓库/snapshots/40位修订")
    files = []
    for path in sorted(snapshot.rglob("*")):
        if not path.is_file() or path.name == ".gitattributes":
            continue
        # HF 原始缓存中只有指向 blobs 的链接来自仓库，忽略 MLX 运行时生成的 tokenizer.json。
        if (repo / "blobs").is_dir() and not path.is_symlink():
            continue
        rel = path.relative_to(snapshot).as_posix()
        if not re.fullmatch(r"[A-Za-z0-9_-][A-Za-z0-9_.-]*(/[A-Za-z0-9_-][A-Za-z0-9_.-]*)*", rel):
            raise ValueError("不支持隐藏文件或特殊文件名")
        if path.suffix not in {".json", ".safetensors", ".txt", ".model", ".tiktoken", ".jinja"}:
            continue
        # 共享缓存的分桶名与原仓库的 SHA-256 不同，校验快照直接指向的原始 blob 名。
        target = path.resolve()
        shared = repo.resolve() not in target.parents
        if shared and (not re.fullmatch("[0-9a-f]{64}", target.name)
                       or target != repo.resolve().parent / "blobs" / target.name[:2] / target.name):
            raise ValueError("链接超出仓库")
        if not path.stat().st_size:
            raise ValueError("文件为空或链接超出仓库")
        digest = hashlib.sha256()
        with path.open("rb") as stream:
            for block in iter(lambda: stream.read(1 << 20), b""):
                digest.update(block)
        if shared and (not path.is_symlink() or path.readlink().name != digest.hexdigest()):
            raise ValueError("共享文件校验失败")
        files.append(dict(path=rel, size=path.stat().st_size, sha256=digest.hexdigest()))
    config = "v3/config.json" if parts[1:] == ["mlx-community", "DeepFilterNet-mlx"] else "config.json"
    if not any(f["path"].endswith(".safetensors") for f in files) or not any(f["path"] == config for f in files):
        raise ValueError("缺少权重或配置")
    return dict(repository="/".join(parts[1:]), revision=snapshot.name, files=files)


if __name__ == "__main__":
    print(json.dumps(manifest(Path(sys.argv[1])), indent=2))
