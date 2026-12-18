#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
#
# M0 ⑦ 全流程：逐句合成 → 拼成 gap / nogap 两组 → align-spike（吸附 / 不吸附）→ check-align。
# 结果在 out/align/ 下，汇总到 out/align/summary.txt。
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
FETCH="$ROOT/scripts/fetch-models.sh"
BIN="$HERE/.build-xc/Build/Products/Release"
OUT="$HERE/out/align"
mkdir -p "$OUT"
: > "$OUT/summary.txt"

TTS_MODEL="$("$FETCH" --path tts-1.7b-custom)"
ALIGNER="$("$FETCH" --path aligner)"

for lang in zh en; do
  lines="$ROOT/scripts/fixtures/align/$lang.json"
  if [ ! -f "$OUT/wav-$lang/align-$lang-00.wav" ]; then
    echo "==> 合成 $lang 逐句音频"
    "$BIN/tts-spike" --mode custom --model "$TTS_MODEL" --input "$lines" --out "$OUT/wav-$lang" > "$OUT/tts-$lang.log"
  fi
  for mode in gap nogap; do
    prefix="$OUT/$lang-$mode"
    python3 -I "$HERE/make-align-data.py" "$OUT/wav-$lang" "$lines" "$prefix" "$mode"
    for snap in snap nosnap; do
      extra=(); [ "$snap" = nosnap ] && extra=(--no-snap 1)
      "$BIN/align-spike" --model "$ALIGNER" --audio "$prefix.wav" --lines "$lines" \
        --out "$prefix.$snap.json" ${extra[@]+"${extra[@]}"} > "$prefix.$snap.log" 2>&1
      result="$("$HERE/check-align.sh" "$prefix.$snap.json" "$prefix.truth.json" || true)"
      echo "$lang-$mode-$snap: $result" | tee -a "$OUT/summary.txt"
    done
  done
done
