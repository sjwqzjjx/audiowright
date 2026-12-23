#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
#
# 把开发常用的模型从外置盘复制一份到项目的 models/hub（不进 git）。
# 保持 HF 缓存的目录结构（models--org--name/snapshots/<sha>/），符号链接解开成真实文件，
# fetch-models.sh 会优先在这里查找。这样 XPC 服务和测试读模型时不用访问外置盘，
# 也就不会每次重新签名后都弹“可移除宗卷”的授权框。
#
# 用法：scripts/localize-models.sh [name...]
#       默认：tts-0.6b-custom tts-1.7b-custom tts-0.6b-base asr-0.6b
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DEST="$ROOT/models/hub"
NAMES=("$@")
[ "${#NAMES[@]}" -gt 0 ] || NAMES=(tts-0.6b-custom tts-1.7b-custom tts-0.6b-base asr-0.6b)

for name in "${NAMES[@]}"; do
  # 只在外置盘里找源快照，避免把项目里的副本当成源
  src="$(AW_MODEL_CACHES="${AW_EXTERNAL_MODEL_CACHES:-/Volumes/dataspace/huggingface/hub:/Volumes/dataspace/huggingface/cache}" \
    "$ROOT/scripts/fetch-models.sh" --path "$name")" || { echo "FAIL: 外置盘上找不到 $name" >&2; exit 1; }
  snap="$(basename "$src")"
  folder="$(basename "$(dirname "$(dirname "$src")")")"   # models--org--name
  target="$DEST/$folder/snapshots/$snap"
  if [ -e "$target/config.json" ] || [ -e "$target/v3/config.json" ]; then
    echo "已存在：$name → $target"
    continue
  fi
  echo "复制 ${name}（$(du -shL "$src" | cut -f1)）→ $target"
  # 先复制到 snapshots 之外的临时目录，复制完再挪进去，避免半成品被 fetch-models.sh 当成可用快照
  mkdir -p "$DEST/.partial"
  tmp="$(mktemp -d "$DEST/.partial/$folder-$snap.XXXXXX")"
  cp -RL "$src/." "$tmp/"
  mkdir -p "$(dirname "$target")"
  mv "$tmp" "$target"
done
rmdir "$DEST/.partial" 2>/dev/null || true
