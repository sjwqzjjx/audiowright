#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
#
# M0 ② 全流程：构建 → VoiceDesign 生成参考样音 → custom / clone / design → 0.6B 对照 → ASR 验收。
# 输出在 out/ 下，每次运行的 metrics 汇总到 out/metrics.txt。
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
FETCH="$ROOT/scripts/fetch-models.sh"
SENTENCES="$ROOT/scripts/fixtures/tts-sentences.json"
OUT="$HERE/out"
BIN="$HERE/.build-xc/Build/Products/Release/tts-spike"
mkdir -p "$OUT"
: > "$OUT/metrics.txt"

echo "==> 构建 tts-spike（Release）"
(cd "$HERE" && xcodebuild -scheme tts-spike -skipMacroValidation -configuration Release -destination 'platform=macOS' \
  -derivedDataPath .build-xc build > "$OUT/build.log" 2>&1) || { tail -30 "$OUT/build.log"; exit 1; }

run() {
  local label="$1"; shift
  echo "==> $label"
  "$BIN" "$@" | tee "$OUT/$label.log" | grep -E "^(✓|M0-METRICS)" || true
  grep "^M0-METRICS" "$OUT/$label.log" | sed "s/^M0-METRICS/$label/" >> "$OUT/metrics.txt"
}

# 1. 用 VoiceDesign 生成中英文参考样音（合成声音，不对应真人），作为克隆参考
REF_JSON="$OUT/ref-sentences.json"
cat > "$REF_JSON" <<'JSON'
[
  { "id": "ref-zh", "lang": "Chinese", "text": "今天的风有点大，我们还是早点回家吧，路上小心。", "voice": null },
  { "id": "ref-en", "lang": "English", "text": "The wind is picking up, so let's head home early and be careful on the way.", "voice": null }
]
JSON
run design-ref --mode design --candidates 1 --model "$("$FETCH" --path tts-1.7b-design)" \
  --design "三十多岁的女性，声音温暖沉稳，吐字清楚，语速适中" --input "$REF_JSON" --out "$OUT/ref"
# 对话场景（Task 6/8）需要第二个说话人：同样两句，换成男声，文件名加 -m
REF_M_JSON="$OUT/ref-sentences-m.json"
sed -E 's/"ref-(zh|en)"/"ref-\1-m"/g' "$REF_JSON" > "$REF_M_JSON"
run design-ref-m --mode design --candidates 1 --model "$("$FETCH" --path tts-1.7b-design)" \
  --design "四十岁左右的男性，声音低沉有磁性，语气平和，语速适中" --input "$REF_M_JSON" --out "$OUT/ref"
python3 -I -c "
import json
for f in ('$REF_JSON', '$REF_M_JSON'):
    for it in json.load(open(f)):
        open('$OUT/ref/' + it['id'] + '.txt', 'w').write(it['text'])"

# 2. 三种模式（1.7B）
run custom-1.7b --mode custom --model "$("$FETCH" --path tts-1.7b-custom)" --input "$SENTENCES" --out "$OUT/custom-1.7b"
run clone-1.7b --mode clone --model "$("$FETCH" --path tts-1.7b-base)" --input "$SENTENCES" --out "$OUT/clone-1.7b" \
  --ref-wav "$OUT/ref/ref-zh.wav" --ref-text "$OUT/ref/ref-zh.txt"
run design-1.7b --mode design --model "$("$FETCH" --path tts-1.7b-design)" --input "$SENTENCES" --out "$OUT/design-1.7b" \
  --design "一位年迈的男性说书人，声音沙哑，语气从容，带一点笑意"

# 3. 0.6B 对照（8 GB 档位）
run custom-0.6b --mode custom --model "$("$FETCH" --path tts-0.6b-custom)" --input "$SENTENCES" --out "$OUT/custom-0.6b"
run clone-0.6b --mode clone --model "$("$FETCH" --path tts-0.6b-base)" --input "$SENTENCES" --out "$OUT/clone-0.6b" \
  --ref-wav "$OUT/ref/ref-zh.wav" --ref-text "$OUT/ref/ref-zh.txt"

# 4. 验收
status=0
for d in custom-1.7b clone-1.7b custom-0.6b clone-0.6b; do
  echo "==> 验收 $d"
  "$HERE/check-tts.sh" "$OUT/$d" "$SENTENCES" | tee "$OUT/check-$d.txt" || status=1
done
echo "==> metrics"
cat "$OUT/metrics.txt"
exit $status
