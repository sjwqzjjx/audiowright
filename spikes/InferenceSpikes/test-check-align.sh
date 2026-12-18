#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
#
# check-align.sh 的自测：切点落在句间静音里应当通过，切进语音应当失败。
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
T="$(mktemp -d)"; trap 'rm -rf "$T"' EXIT
# 两句：第 0 句语音 100–1000 ms（文件 0–1100），第 1 句语音 1500–2400 ms（文件 1400–2500）
cat > "$T/truth.json" <<'J'
[{"index":0,"start_ms":0,"end_ms":1100,"speech_start_ms":100,"speech_end_ms":1000},
 {"index":1,"start_ms":1400,"end_ms":2500,"speech_start_ms":1500,"speech_end_ms":2400}]
J
# (a) 切点都在静音里，但离文件边界 100–300 ms
echo '[{"index":0,"start_ms":50,"end_ms":1250},{"index":1,"start_ms":1250,"end_ms":2450}]' > "$T/in-gap.json"
# (b) 第 1 句起点切进语音 100 ms
echo '[{"index":0,"start_ms":50,"end_ms":1250},{"index":1,"start_ms":1600,"end_ms":2450}]' > "$T/into-speech.json"
fail=0
"$HERE/check-align.sh" "$T/in-gap.json" "$T/truth.json" > "$T/a.out" || { echo "✗ 切在静音里却判失败：$(cat "$T/a.out")"; fail=1; }
if "$HERE/check-align.sh" "$T/into-speech.json" "$T/truth.json" > "$T/b.out"; then echo "✗ 切进语音却判通过：$(cat "$T/b.out")"; fail=1; fi
grep -q '"max_intrusion_ms": 100' "$T/b.out" || { echo "✗ 切入毫秒数不对：$(cat "$T/b.out")"; fail=1; }
[ "$fail" = 0 ] && echo "PASS test-check-align"
exit $fail
