#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
#
# M1：Qwen3-TTS 全部变体 × {整块解码, 0.8 秒小块解码} 实测。
# 每组跑 10 句测试集（含 240 字长句），统一 512 MB 缓存上限，记录进程峰值、活跃峰值、RTF，
# 再用 check-tts.sh 做 ASR 回听，最后逐句比较两种解码方式的音频是否一致。
# 依赖 run-tts.sh 生成过的克隆参考音 out/ref/ref-zh.wav。
# 用法：run-tts-matrix.sh [变体...]（默认全部：custom-0.6b clone-0.6b custom-1.7b clone-1.7b design-1.7b）
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
FETCH="$ROOT/scripts/fetch-models.sh"
SENTENCES="$ROOT/scripts/fixtures/tts-sentences.json"
OUT="$HERE/out/matrix"
BIN="$HERE/.build-xc/Build/Products/Release/tts-spike"
REF="$HERE/out/ref"
CACHE_MB=512
INTERVAL=0.8
DESIGN_PROMPT="一位年迈的男性说书人，声音沙哑，语气从容，带一点笑意"

[ -f "$REF/ref-zh.wav" ] || { echo "缺少克隆参考音 $REF/ref-zh.wav，先运行 run-tts.sh" >&2; exit 1; }
mkdir -p "$OUT"

echo "==> 构建 tts-spike（Release）"
(cd "$HERE" && xcodebuild -scheme tts-spike -skipMacroValidation -configuration Release -destination 'platform=macOS' \
  -derivedDataPath .build-xc build > "$OUT/build.log" 2>&1) || { tail -30 "$OUT/build.log"; exit 1; }

# 变体 → tts-spike 参数
variant_args() {
  case "$1" in
    custom-0.6b) echo "--mode custom --model $("$FETCH" --path tts-0.6b-custom)" ;;
    custom-1.7b) echo "--mode custom --model $("$FETCH" --path tts-1.7b-custom)" ;;
    clone-0.6b)  echo "--mode clone --model $("$FETCH" --path tts-0.6b-base)" ;;
    clone-1.7b)  echo "--mode clone --model $("$FETCH" --path tts-1.7b-base)" ;;
    design-1.7b) echo "--mode design --candidates 1 --model $("$FETCH" --path tts-1.7b-design)" ;;
    *) echo "未知变体：$1" >&2; exit 2 ;;
  esac
}

run_one() {
  local variant="$1" decode="$2" dir="$OUT/$1-$2"
  local extra=()
  [ "$decode" = stream ] && extra=(--decode-interval "$INTERVAL")
  case "$variant" in
    clone-*)  extra+=(--ref-wav "$REF/ref-zh.wav" --ref-text "$REF/ref-zh.txt") ;;
    design-*) extra+=(--design "$DESIGN_PROMPT") ;;
  esac
  echo "==> $variant / $decode"
  # shellcheck disable=SC2046  # variant_args 输出的是按空格分隔的参数（路径里没有空格）
  "$BIN" $(variant_args "$variant") --input "$SENTENCES" --out "$dir" --cache-limit-mb "$CACHE_MB" \
    ${extra[@]+"${extra[@]}"} > "$dir.log" 2>&1 || { tail -5 "$dir.log"; return 1; }
  "$HERE/check-tts.sh" "$dir" "$SENTENCES" > "$dir.check.txt" 2>&1 || true
  tail -1 "$dir.check.txt"
}

VARIANTS=("$@")
[ "${#VARIANTS[@]}" -gt 0 ] || VARIANTS=(custom-0.6b clone-0.6b custom-1.7b clone-1.7b design-1.7b)
for v in "${VARIANTS[@]}"; do
  run_one "$v" full
  run_one "$v" stream
done

python3 -I "$HERE/summarize-tts-matrix.py" "$OUT" "$SENTENCES" ${VARIANTS[@]+"${VARIANTS[@]}"} | tee "$OUT/summary.md"
