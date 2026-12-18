#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
#
# M0 ⑦：检查切句边界有没有切进语音。
# 用法：check-align.sh <boundaries.json> <truth.json>
# truth 每句带 speech_start_ms / speech_end_ms（逐句音频里真正有声音的起止，make-align-data.py 生成）。
# 每个切点算“切入语音的毫秒数”：起点晚于本句语音开始（切掉开头）或早于上一句语音结束（带进上一句）；
# 终点早于本句语音结束（切掉结尾）或晚于下一句语音开始（带进下一句）。切点落在句间静音里任何位置都算 0。
# 门槛：所有切点的切入都 <= 30 ms（约一个辅音的长度），达标退出码 0。
# 另外输出相对文件边界的误差（旧口径），只作参考。
set -euo pipefail
[ "$#" -eq 2 ] || { echo "用法：$0 <boundaries.json> <truth.json>" >&2; exit 2; }
python3 -I - "$1" "$2" <<'PY'
import json, sys
GATE_MS = 30
got = {b["index"]: b for b in json.load(open(sys.argv[1]))}
truth = sorted(json.load(open(sys.argv[2])), key=lambda t: t["index"])
missing = [t["index"] for t in truth if t["index"] not in got]
if missing:
    sys.exit(f"FAIL 缺少句子 {missing}")
intrusions = []
for i, t in enumerate(truth):
    g = got[t["index"]]
    prev_end = truth[i - 1]["speech_end_ms"] if i > 0 else None
    next_start = truth[i + 1]["speech_start_ms"] if i + 1 < len(truth) else None
    start_in = max(0, g["start_ms"] - t["speech_start_ms"])
    if prev_end is not None:
        start_in += max(0, prev_end - g["start_ms"])
    end_in = max(0, t["speech_end_ms"] - g["end_ms"])
    if next_start is not None:
        end_in += max(0, g["end_ms"] - next_start)
    intrusions += [start_in, end_in]
errs = sorted(abs(got[t["index"]][k] - t[k]) for t in truth for k in ("start_ms", "end_ms"))
worst_in = max(intrusions)
ok = worst_in <= GATE_MS
print(("PASS" if ok else "FAIL"), json.dumps({
    "max_intrusion_ms": worst_in,
    "cuts_into_speech": sum(x > GATE_MS for x in intrusions),
    "boundaries": len(intrusions),
    "file_boundary_median_err_ms": errs[len(errs) // 2],
    "file_boundary_max_err_ms": errs[-1],
}))
sys.exit(0 if ok else 1)
PY
