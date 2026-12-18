#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
#
# M1 内存验收：Qwen3-TTS 0.6B 合成 240 字长句，进程峰值（phys_footprint 峰值）必须 <= 4096 MB，
# 这样 8 GB 机器扣掉系统和 App 后还放得下。设 512 MB 缓存上限、按 0.8 秒小块解码。
# 用法：check-tts-memory.sh [额外传给 tts-spike 的参数...]
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
LIMIT_MB=4096
SENTENCES="$ROOT/scripts/fixtures/tts-sentences.json"
T="$(mktemp -d)"; trap 'rm -rf "$T"' EXIT
python3 -I - "$SENTENCES" "$T/long.json" <<'PY'
import json, sys
items = json.load(open(sys.argv[1]))
json.dump([max(items, key=lambda x: len(x["text"]))], open(sys.argv[2], "w"), ensure_ascii=False)
PY
"$HERE/.build-xc/Build/Products/Release/tts-spike" --mode custom \
  --model "$("$ROOT/scripts/fetch-models.sh" --path tts-0.6b-custom)" \
  --input "$T/long.json" --out "$T" --cache-limit-mb 512 "$@" > "$T/log" 2>&1 || { tail -5 "$T/log"; exit 1; }
python3 -I - "$T/log" "$LIMIT_MB" <<'PY'
import json, re, sys
m = json.loads(re.search(r"M0-METRICS (.*)", open(sys.argv[1]).read())[1])
peak, limit = m["peak_memory_mb"], float(sys.argv[2])
ok = peak <= limit
print(("PASS" if ok else "FAIL"), json.dumps({"peak_memory_mb": round(peak), "mlx_active_peak_mb": round(m["mlx_active_peak_mb"]), "limit_mb": limit, "rtf": round(m["rtf"], 3), "audio_s": m["audio_s"]}))
sys.exit(0 if ok else 1)
PY
