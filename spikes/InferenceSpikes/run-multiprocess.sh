#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
#
# M1 并发实测：同时启动 P 个独立进程，每个进程串行合成同样的测试句（不含 240 字长句），看总吞吐和内存。
# 同一进程内多路并发没有提速（mlx-swift 的全局 evalLock 把求值串行化），所以只测多进程。
# 用法：run-multiprocess.sh <模型名，如 tts-0.6b-custom> <进程数...>
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
NAME="$1"; shift
M="$("$ROOT/scripts/fetch-models.sh" --path "$NAME")"
B="$HERE/.build-xc/Build/Products/Release/concurrency-probe"
OUT="$HERE/out/multiprocess/$NAME"
mkdir -p "$OUT"
for P in "$@"; do
  rm -rf "$OUT/p$P"; mkdir -p "$OUT/p$P"
  for i in $(seq 1 "$P"); do
    "$B" --model "$M" --lanes 1 --repeat 1 --skip-long 1 --cache-limit-mb 512 \
      --input "$ROOT/scripts/fixtures/tts-sentences.json" --out "$OUT/p$P/$i" > "$OUT/p$P/$i.log" 2>&1 &
  done
  wait
  python3 -I - "$P" "$OUT/p$P"/*.log <<'PY'
import json, re, sys
p = int(sys.argv[1])
ms = [json.loads(re.search(r"M0-METRICS (.*)", open(f).read())[1]) for f in sys.argv[2:]]
serial = [m["serial_s"] for m in ms]
audio = sum(m["audio_s"] for m in ms)
peaks = [m["peak_memory_mb"] for m in ms]
print(f"P={p} 每进程耗时 {min(serial):.1f}–{max(serial):.1f} s，总吞吐 {audio / max(serial):.2f} 秒音频/秒，"
      f"单进程峰值 {max(peaks)/1024:.2f} GB，合计 {sum(peaks)/1024:.1f} GB")
PY
done
