#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
#
# M0 ⑦：把 Task 6 的 VibeVoice 真实对话切回句子，每句导出 wav，再用 ASR 回听（check-tts.sh）。
# 前提：spikes/dialogue/out/swift/vibevoice-{zh,en}.wav 已生成，align-spike / tts-spike 已构建。
# 输出：out/align/real-<lang>.json（切点）、out/align/real-<lang>-cut/NN.wav、asr.json。
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
BIN="$HERE/.build-xc/Build/Products/Release"
DIALOGUE="$ROOT/spikes/dialogue/out/swift"
OUT="$HERE/out/align"
ALIGNER="$("$ROOT/scripts/fetch-models.sh" --path aligner)"
mkdir -p "$OUT"

for sc in zh en; do
  lang=$([ "$sc" = zh ] && echo Chinese || echo English)
  cut="$OUT/real-$sc-cut"
  rm -rf "$cut"; mkdir -p "$cut"
  # 场景 → align-spike 的 lines，以及 check-tts.sh 的逐句 sentences.json（id 00、01…）
  python3 -I - "$ROOT/scripts/fixtures/dialogue/scene-$sc.json" "$lang" "$OUT/real-$sc.lines.json" "$cut/sentences.json" <<'PY'
import json, sys
scene, lang, lines_out, sentences_out = sys.argv[1:5]
lines = json.load(open(scene))["lines"]
json.dump([{"text": l["text"], "lang": lang} for l in lines], open(lines_out, "w"), ensure_ascii=False)
json.dump([{"id": f"{i:02d}", "lang": lang, "text": l["text"], "voice": None} for i, l in enumerate(lines)],
          open(sentences_out, "w"), ensure_ascii=False)
PY
  "$BIN/align-spike" --model "$ALIGNER" --audio "$DIALOGUE/vibevoice-$sc.wav" --lines "$OUT/real-$sc.lines.json" \
    --out "$OUT/real-$sc.json" > "$OUT/real-$sc.log" 2>&1
  python3 -I - "$OUT/real-$sc.json" "$DIALOGUE/vibevoice-$sc.wav" "$cut" <<'PY'
import json, subprocess, sys
bounds, wav, cut = sys.argv[1:4]
for b in json.load(open(bounds)):
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-i", wav, "-ss", str(b["start_ms"] / 1000),
                    "-to", str(b["end_ms"] / 1000), f"{cut}/{b['index']:02d}.wav"], check=True)
PY
  echo "==> $sc 切句 ASR 回听"
  "$HERE/check-tts.sh" "$cut" "$cut/sentences.json" | tail -1 || true
done
