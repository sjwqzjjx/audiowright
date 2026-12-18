#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
#
# M0 ⑦：对比切句边界和真实边界。
# 用法：check-align.sh <boundaries.json> <truth.json>
# 每句的起点和终点各算一个边界，输出绝对误差的中位数、p95、最大值。
# 门槛：中位数 <= 50 ms 且 p95 <= 150 ms，达标退出码 0。
set -euo pipefail
[ "$#" -eq 2 ] || { echo "用法：$0 <boundaries.json> <truth.json>" >&2; exit 2; }
python3 -I - "$1" "$2" <<'PY'
import json, sys
got = {b["index"]: b for b in json.load(open(sys.argv[1]))}
truth = json.load(open(sys.argv[2]))
missing = [t["index"] for t in truth if t["index"] not in got]
if missing:
    sys.exit(f"FAIL 缺少句子 {missing}")
errs = sorted(abs(got[t["index"]][k] - t[k]) for t in truth for k in ("start_ms", "end_ms"))
def pct(p):
    return errs[min(len(errs) - 1, int(round(p * (len(errs) - 1))))]
median, p95, worst = pct(0.5), pct(0.95), errs[-1]
ok = median <= 50 and p95 <= 150
print(("PASS" if ok else "FAIL"), json.dumps({"median_err_ms": median, "p95_err_ms": p95, "max_err_ms": worst, "boundaries": len(errs)}))
sys.exit(0 if ok else 1)
PY
