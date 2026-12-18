#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
#
# 用 acestep.cpp 生成一段纯音乐（无人声）。
# 用法：spikes/music/gen-music.sh "<描述>" <秒数> <out.wav>
# 打印一行 metrics：{"seconds":…, "wall_s":…, "peak_memory_mb":…}
#
# 走 ace-lm → ace-synth 命令行管道（与 ace-server 同一套核心库），模型目录就是外置盘上的 HF 快照。
# 模型可用环境变量覆盖：ACE_LM（默认 1.7B Q8_0）、ACE_DIT（默认 turbo Q4_K_M）。
set -euo pipefail

[ "$#" -eq 3 ] || { echo "用法：$0 \"<描述>\" <秒数> <out.wav>" >&2; exit 2; }
CAPTION="$1"; SECONDS_WANTED="$2"; OUT="$3"
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
ACE="${AW_THIRDPARTY:-$HOME/aw-thirdparty}/acestep.cpp/build"
MODELS="$("$ROOT/scripts/fetch-models.sh" --path acestep-gguf)"
LM="${ACE_LM:-acestep-5Hz-lm-1.7B-Q8_0.gguf}"
DIT="${ACE_DIT:-acestep-v15-turbo-Q4_K_M.gguf}"
[ -x "$ACE/ace-lm" ] || { echo "先运行 spikes/music/build-acestep.sh" >&2; exit 1; }

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

python3 -I - "$CAPTION" "$SECONDS_WANTED" "$LM" "$DIT" > "$WORK/request.json" <<'PY'
import json, sys
caption, seconds, lm, dit = sys.argv[1:5]
print(json.dumps({
    "caption": caption,
    "lyrics": "[Instrumental]",
    "duration": float(seconds),
    "vocal_language": "unknown",
    "seed": 42,
    "output_format": "wav16",
    "lm_model": lm,
    "synth_model": dit,
}, ensure_ascii=False))
PY

peak_mb() { python3 -I -c "
import re, sys
m = re.search(r'(\d+)\s+peak memory footprint', open(sys.argv[1]).read())
print(round(int(m.group(1)) / 2**20) if m else 0)" "$1"; }

start=$(python3 -I -c 'import time; print(time.time())')
/usr/bin/time -l "$ACE/ace-lm" --models "$MODELS" --request "$WORK/request.json" > "$WORK/lm.log" 2>&1 \
  || { tail -20 "$WORK/lm.log" >&2; exit 1; }
/usr/bin/time -l "$ACE/ace-synth" --models "$MODELS" --request "$WORK/request0.json" > "$WORK/synth.log" 2>&1 \
  || { tail -20 "$WORK/synth.log" >&2; exit 1; }
wall=$(python3 -I -c "import time; print(round(time.time() - $start, 1))")

produced="$(ls "$WORK"/request0*.wav | head -1)"
mkdir -p "$(dirname "$OUT")"
mv "$produced" "$OUT"
lm_peak=$(peak_mb "$WORK/lm.log"); synth_peak=$(peak_mb "$WORK/synth.log")
seconds=$(python3 -I -c "
import wave, sys
with wave.open(sys.argv[1]) as w: print(round(w.getnframes() / w.getframerate(), 2))" "$OUT")
echo "{\"seconds\": $seconds, \"wall_s\": $wall, \"peak_memory_mb\": $(( lm_peak > synth_peak ? lm_peak : synth_peak )), \"lm_peak_mb\": $lm_peak, \"synth_peak_mb\": $synth_peak}"
