#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
# 只运行本地回放与故障夹具。结果只有场景、状态、计数和总用时，绝不打包原始日志。
# PASS 全部运行并通过；PARTIAL 有测试被跳过；SKIP 一项都没运行；FAIL 有失败。
# AW_M7_STRICT=1（CI 使用）时，PARTIAL 和 SKIP 也返回非零。
set -euo pipefail
cd "$(dirname "$0")/.."
out=${1:?请指定新建的匿名结果目录}
mkdir "$out"
out=$(cd "$out" && pwd)
log=$(mktemp)
trap 'rm -f "$log"' EXIT
report="$out/results.tsv"
# 没有 Git 元数据的导出副本里提交号为 unknown，由维护者补记来源。
{
    printf '# commit\t%s\n' "$(git rev-parse --short=12 HEAD 2>/dev/null || echo unknown)$(
        [[ -z "$(git status --porcelain 2>/dev/null)" ]] || echo '+未提交改动')"
    printf '# tools\t%s; %s; %s\n' "$(rustc --version | cut -d' ' -f1-2)" \
        "$(swift --version 2>/dev/null | sed -n 's/.*\(Swift version [0-9.]*\).*/\1/p' | head -1)" "$(python3 --version)"
} > "$report"
printf 'scenario\tstatus\tpassed\tskipped\tfailed\tseconds\n' >> "$report"
failed=0
run() {
    local id=$1 begin=$SECONDS status=PASS code=0 passed skipped bad
    shift
    "$@" >"$log" 2>&1 || code=$?
    IFS=$'\t' read -r passed skipped bad < <(python3 -I scripts/m7-test-summary.py log "$log")
    if [[ $code != 0 || $bad != 0 ]]; then
        status=FAIL
        tail -30 "$log" >&2
    elif [[ $passed == 0 ]]; then status=SKIP
    elif [[ $skipped != 0 ]]; then status=PARTIAL
    fi
    if [[ $status == FAIL || ( $status != PASS && "${AW_M7_STRICT:-0}" == 1 ) ]]; then failed=1; fi
    printf '%s\t%s\t%s\t%s\t%s\t%s\n' "$id" "$status" "$passed" "$skipped" "$bad" "$((SECONDS-begin))" | tee -a "$report"
}
rust() { (cd core && cargo test --offline --locked --release "$@"); }
run migration rust -p aw-project --test migrate --test open --test history_safety
run replay rust -p aw-cloud --test openai --test volc
run billing rust -p aw-project --test billing
run editing rust -p aw-casting --test job_edits --test eval_import --test eval_long
run storage rust -p aw-render --test render_storage
run cancellation rust -p aw-render --test render_control --test responsiveness
run export rust -p aw-ffi --test export_lifecycle --test mix --test playback_mix
run stereo rust -p aw-dsp --test stereo_master
run downloads scripts/m7-swift-test.sh
run faults python3 -I scripts/tests/m7-faults.py
exit "$failed"
