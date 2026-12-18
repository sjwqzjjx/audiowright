#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
#
# M0 ⑥：用 sfx-spike（MOSS-SoundEffect 的 MLX-Swift 移植）生成音效。
# 用法：spikes/music/run-sfx.sh "<英文描述>" <秒数> <out.wav> [步数]
#
# 绕过上游问题：WanPrompter.loadTokenizer 在 tokenizer/ 没有 config.json 时，会把文件 copyItem 到临时目录，
# 而 HF 缓存里的文件是相对路径符号链接，复制过去就断了。这里在外置盘建一个“视图目录”：
# 大文件用绝对路径符号链接指回快照，tokenizer/ 复制成实体文件并补上 config.json。
set -euo pipefail
[ "$#" -ge 3 ] || { echo "用法：$0 \"<描述>\" <秒数> <out.wav> [步数]" >&2; exit 2; }
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
SNAP="$("$ROOT/scripts/fetch-models.sh" --path moss-sfx-4bit)"
VIEW="${AW_MODEL_VIEWS:-/Volumes/dataspace/aw-models/views}/moss-sfx-4bit"
case "$VIEW" in /Volumes/*) ;; *) echo "视图目录必须在外置盘：$VIEW" >&2; exit 4 ;; esac

if [ ! -f "$VIEW/tokenizer/config.json" ]; then
  rm -rf "$VIEW"
  # 目录建成真实目录（FileManager 不跟随指向目录的符号链接去列内容），文件链接到 blob 的绝对路径
  (cd "$SNAP" && find . -type l -o -type f) | while read -r rel; do
    mkdir -p "$VIEW/$(dirname "$rel")"
    ln -s "$(python3 -I -c 'import os,sys; print(os.path.realpath(sys.argv[1]))' "$SNAP/$rel")" "$VIEW/$rel"
  done
  rm -rf "$VIEW/tokenizer"
  cp -RL "$SNAP/tokenizer" "$VIEW/tokenizer"
  printf '{"model_type": "qwen3"}\n' > "$VIEW/tokenizer/config.json"
fi

"$ROOT/spikes/InferenceSpikes/.build-xc/Build/Products/Release/sfx-spike" \
  --model "$VIEW" --prompt "$1" --seconds "$2" --out "$3" --steps "${4:-100}"
