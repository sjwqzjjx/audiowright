#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
#
# TTS 验收：ASR 回听每句，算字错率（中文按字、英文按词），检查长句不截断不重复。
# 用法：check-tts.sh <out-dir> [sentences.json]
# 需要先构建 tts-spike（见 run-tts.sh）。
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../.." && pwd)"
OUT="$1"
SENTENCES="${2:-$ROOT/scripts/fixtures/tts-sentences.json}"
BIN="$HERE/.build-xc/Build/Products/Release/tts-spike"

[ -d "$OUT" ] || { echo "FAIL: 目录不存在：$OUT" >&2; exit 1; }
[ -x "$BIN" ] || { echo "FAIL: 先构建 tts-spike" >&2; exit 1; }

# ASR 模型优先用项目 models/hub 里的副本（scripts/localize-models.sh），否则读外置盘的 HF 缓存
HUB="$ROOT/models/hub"
[ -d "$HUB/models--mlx-community--Qwen3-ASR-0.6B-4bit" ] || HUB=/Volumes/dataspace/huggingface/hub
"$BIN" --mode asr --model "mlx-community/Qwen3-ASR-0.6B-4bit" --hub-cache "$HUB" --input "$SENTENCES" --out "$OUT" > "$OUT/asr.log"

python3 -I - "$OUT" "$SENTENCES" <<'PY'
import json, re, subprocess, sys, unicodedata
out, sentences = sys.argv[1], sys.argv[2]
items = json.load(open(sentences))
asr = json.load(open(f"{out}/asr.json"))

# 只按读音比较：同音的“她/他/它”、阿拉伯数字（按位读）和中文数字、常见英文缩写，听写区分不了，统一后再算错误率
DIGITS = str.maketrans("0123456789", "零一二三四五六七八九")
ABBR = {"dr.": "doctor", "mr.": "mister", "mrs.": "missus", "st.": "saint"}

def normalize(text, lang):
    text = unicodedata.normalize("NFKC", text).lower()
    for k, v in ABBR.items():
        text = text.replace(k, v)
    if lang != "English":
        text = re.sub(r"[她它]", "他", text).replace("〇", "零").translate(DIGITS)
    return text

def tokens(text, lang):
    text = normalize(text, lang)
    if lang == "English":
        return re.findall(r"[a-z0-9']+", text)
    # 中文按字；夹杂的英文单词和数字各算一个 token
    return re.findall(r"[a-z]+|\d+|[\u4e00-\u9fff]", text)

def edit_distance(a, b):
    prev = list(range(len(b) + 1))
    for i, x in enumerate(a, 1):
        cur = [i]
        for j, y in enumerate(b, 1):
            cur.append(min(prev[j] + 1, cur[j - 1] + 1, prev[j - 1] + (x != y)))
        prev = cur
    return prev[-1]

def duration(path):
    r = subprocess.run(["ffprobe", "-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0", path],
                       capture_output=True, text=True, check=True)
    return float(r.stdout.strip())

failed = []
for it in items:
    wav = f"{out}/{it['id']}.wav"
    dur = duration(wav)
    ref, hyp = tokens(it["text"], it["lang"]), tokens(asr.get(it["id"], ""), it["lang"])
    cer = edit_distance(ref, hyp) / max(len(ref), 1)
    is_long = it["id"].endswith("long")
    limit = 0.08 if is_long else 0.05
    ok = dur > 0.5 and cer <= limit
    if is_long:
        chars = len(ref)
        ok = ok and chars * 0.18 <= dur <= chars * 0.35
    print(f"{'PASS' if ok else 'FAIL'} {it['id']:12s} 时长 {dur:6.2f}s  错误率 {cer:6.1%}  识别：{asr.get(it['id'], '')[:40]}")
    if not ok:
        failed.append(it["id"])
print(json.dumps({"failed": failed, "total": len(items)}, ensure_ascii=False))
sys.exit(1 if failed else 0)
PY
