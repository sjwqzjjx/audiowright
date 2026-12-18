#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
#
# M1 内存验收：8 GB 档位用的 Qwen3-TTS 0.6B（预设音色 custom、克隆 clone）合成全部 10 句测试句（含 240 字长句），
# 整组运行的进程峰值（phys_footprint 峰值）都必须 <= 4096 MB，这样 8 GB 机器扣掉系统和 App 后还放得下。
# 设 512 MB 缓存上限、按 0.8 秒小块解码。克隆用 run-tts.sh 生成的合成参考音 out/ref/ref-zh.wav。
# 用法：check-tts-memory.sh [custom|clone ...]（默认两种都查）
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
FETCH="$ROOT/scripts/fetch-models.sh"
BIN="$HERE/.build-xc/Build/Products/Release/tts-spike"
LIMIT_MB=4096
SENTENCES="$ROOT/scripts/fixtures/tts-sentences.json"
REF="$HERE/out/ref"
[ -x "$BIN" ] || { echo "FAIL: 先构建 tts-spike" >&2; exit 1; }

T="$(mktemp -d)"; trap 'rm -rf "$T"' EXIT

check() {
  local mode="$1" args
  case "$mode" in
    custom) args=(--mode custom --model "$("$FETCH" --path tts-0.6b-custom)") ;;
    clone)
      [ -f "$REF/ref-zh.wav" ] || { echo "FAIL: 缺少克隆参考音 $REF/ref-zh.wav，先运行 run-tts.sh" >&2; return 1; }
      args=(--mode clone --model "$("$FETCH" --path tts-0.6b-base)" --ref-wav "$REF/ref-zh.wav" --ref-text "$REF/ref-zh.txt") ;;
    *) echo "未知模式：$mode" >&2; return 2 ;;
  esac
  "$BIN" "${args[@]}" --input "$SENTENCES" --out "$T/$mode" --cache-limit-mb 512 --decode-interval 0.8 \
    > "$T/$mode.log" 2>&1 || { tail -5 "$T/$mode.log"; return 1; }
  python3 -I - "$T/$mode.log" "$LIMIT_MB" "$mode" <<'PY'
import json, re, sys
m = json.loads(re.search(r"M0-METRICS (.*)", open(sys.argv[1]).read())[1])
peak, limit = m["peak_memory_mb"], float(sys.argv[2])
ok = peak <= limit
print(("PASS" if ok else "FAIL"), sys.argv[3], json.dumps({"peak_memory_mb": round(peak), "mlx_active_peak_mb": round(m["mlx_active_peak_mb"]), "limit_mb": limit, "rtf": round(m["rtf"], 3), "audio_s": m["audio_s"]}))
sys.exit(0 if ok else 1)
PY
}

MODES=("$@")
[ "${#MODES[@]}" -gt 0 ] || MODES=(custom clone)
status=0
for mode in "${MODES[@]}"; do check "$mode" || status=1; done
exit $status
