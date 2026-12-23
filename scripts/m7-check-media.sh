#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
# 参数为交付的 M4B、章数、声道数、同一时间线的 SRT。仅打印匿名计数。
set -euo pipefail
[[ $# == 4 ]] || { echo '用法：m7-check-media.sh 书.m4b 章数 声道数 书.srt' >&2; exit 2; }
"$(dirname "$0")/check-m4b.sh" "$1" "$2" >/dev/null
python3 -I - "$1" "$3" "$4" <<'PY'
import json, re, subprocess, sys
from pathlib import Path
meta = json.loads(subprocess.check_output(["ffprobe", "-v", "error", "-select_streams", "a",
    "-show_entries", "stream=channels:format=duration", "-of", "json", sys.argv[1]]))
if [s["channels"] for s in meta["streams"]] != [int(sys.argv[2])]:
    sys.exit("声道数或音轨数量不符")
def ms(value):
    h, m, s, f = map(int, re.split("[:,]", value))
    if m >= 60 or s >= 60:
        sys.exit("字幕时间无效")
    return ((h * 60 + m) * 60 + s) * 1000 + f
blocks = re.split(r"\n\s*\n", Path(sys.argv[3]).read_text(encoding="utf-8-sig").strip())
end = 0
stamp = r"(\d{2,}:\d{2}:\d{2},\d{3})"
for n, block in enumerate(blocks, 1):
    lines = block.splitlines()
    match = re.fullmatch(stamp + " --> " + stamp, lines[1]) if len(lines) >= 3 else None
    if not match or lines[0] != str(n):
        sys.exit("字幕条目格式错误")
    start, stop = map(ms, match.groups())
    if not end <= start < stop <= float(meta["format"]["duration"]) * 1000 + 100:
        sys.exit("字幕倒序、重叠或超出音频时长")
    end = stop
print("声道和字幕检查通过，字幕条数", len(blocks))
PY
