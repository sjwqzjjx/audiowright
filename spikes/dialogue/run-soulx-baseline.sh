#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
#
# M0 ⑤ Step 2：SoulX-Podcast 的 Python MLX 参考基线（suzuke/soulx-podcast-mlx，Apache-2.0）。
# 代码在 ~/aw-thirdparty（不进仓库），原始权重和转换后的权重都放外置盘。
# 用法：spikes/dialogue/run-soulx-baseline.sh   （先跑过 spikes/InferenceSpikes/run-tts.sh 生成参考样音）
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
SOULX="${AW_THIRDPARTY:-$HOME/aw-thirdparty}/soulx-podcast-mlx"
MLX_AUDIO="${AW_THIRDPARTY:-$HOME/aw-thirdparty}/mlx-audio"   # Blaizzy/mlx-audio（MIT），固定 4ee9539
WEIGHTS="${AW_SOULX_WEIGHTS:-/Volumes/dataspace/aw-models/soulx-podcast-mlx-weights}"
# SOULX_CACHE_LIMIT_MB>0 时先 mx.set_cache_limit，再跑 pipeline.py（和 Swift spike 的 --cache-limit-mb 对照）
CACHE_MB="${SOULX_CACHE_LIMIT_MB:-0}"
OUT="$ROOT/spikes/dialogue/out/soulx"
[ "$CACHE_MB" -gt 0 ] && OUT="$OUT-cache$CACHE_MB"
MODEL="$("$ROOT/scripts/fetch-models.sh" --path soulx)"

case "$WEIGHTS" in /Volumes/*) ;; *) echo "转换后的权重必须放外置盘：$WEIGHTS" >&2; exit 4 ;; esac
[ -d "$SOULX/.venv" ] || { echo "先在 $SOULX 里 uv sync --extra convert" >&2; exit 1; }
[ -d "$MLX_AUDIO/mlx_audio" ] || { echo "先克隆 Blaizzy/mlx-audio 到 $MLX_AUDIO 并 checkout 4ee9539" >&2; exit 1; }

# 上游仓库漏提交了 soulx_mlx/assets/mel_filters.npz（就是 Whisper 的 mel 滤波器，openai/whisper，MIT），按固定版本补上并校验
MEL="$SOULX/soulx_mlx/assets/mel_filters.npz"
MEL_SHA=7450ae70723a5ef9d341e3cee628c7cb0177f36ce42c44b7ed2bf3325f0f6d4c
if [ ! -f "$MEL" ]; then
  mkdir -p "$(dirname "$MEL")"
  curl -sSfL -o "$MEL.tmp" https://raw.githubusercontent.com/openai/whisper/v20240930/whisper/assets/mel_filters.npz
  [ "$(shasum -a 256 "$MEL.tmp" | cut -d" " -f1)" = "$MEL_SHA" ] || { rm -f "$MEL.tmp"; echo "mel_filters.npz 校验失败" >&2; exit 1; }
  mv "$MEL.tmp" "$MEL"
fi
mkdir -p "$OUT" "$WEIGHTS"

if [ ! -f "$WEIGHTS/flow_mlx.safetensors" ] || [ ! -f "$WEIGHTS/hift_mlx.safetensors" ]; then
  echo "==> 一次性转换 flow / hift 权重 → $WEIGHTS"
  (cd "$SOULX" && MLX_AUDIO_PATH="$MLX_AUDIO" uv run python -I convert_weights.py "$MODEL" "$WEIGHTS")
fi

: > "$OUT/metrics.txt"
for scene in scene-zh scene-en; do
  script="$OUT/$scene.soulx.json"
  # 场景格式 → SoulX 脚本格式（参考音频改成绝对路径）
  python3 -I - "$ROOT" "$ROOT/scripts/fixtures/dialogue/$scene.json" "$script" <<'PY'
import json, os, sys
root, src, dst = sys.argv[1:4]
s = json.load(open(src))
json.dump({
    "speakers": {sp["id"]: {"prompt_audio": os.path.join(root, sp["ref_wav"]), "prompt_text": sp["ref_text"]}
                 for sp in s["speakers"]},
    "text": [[l["speaker"], l["text"]] for l in s["lines"]],
}, open(dst, "w"), ensure_ascii=False, indent=2)
PY
  echo "==> $scene"
  start=$(python3 -I -c 'import time; print(time.time())')
  (cd "$SOULX/soulx_mlx" && SOULX_MLX_WEIGHTS="$WEIGHTS" MLX_AUDIO_PATH="$MLX_AUDIO" \
    /usr/bin/time -l "$SOULX/.venv/bin/python" -c '
import runpy, sys
import mlx.core as mx
mb = int(sys.argv[1])
if mb > 0:
    mx.set_cache_limit(mb << 20)
sys.argv = sys.argv[2:]
runpy.run_path(sys.argv[0], run_name="__main__")' "$CACHE_MB" pipeline.py "$script" "$MODEL" "$OUT/$scene.wav") \
    > "$OUT/$scene.log" 2>&1 || { tail -30 "$OUT/$scene.log"; exit 1; }
  python3 -I - "$start" "$OUT/$scene.wav" "$OUT/$scene.log" "$scene" >> "$OUT/metrics.txt" <<'PY'
import json, re, sys, time, wave
start, wav, log, scene = float(sys.argv[1]), sys.argv[2], sys.argv[3], sys.argv[4]
wall = time.time() - start
with wave.open(wav) as w:
    audio = w.getnframes() / w.getframerate()
text = open(log).read()
peak = re.search(r"(\d+)\s+peak memory footprint", text)
print(scene, json.dumps({"wall_s_incl_load": round(wall, 1), "audio_s": round(audio, 1),
                         "rtf_incl_load": round(wall / audio, 3),
                         "peak_memory_mb": round(int(peak.group(1)) / 2**20) if peak else None}))
PY
  tail -1 "$OUT/metrics.txt"
done
