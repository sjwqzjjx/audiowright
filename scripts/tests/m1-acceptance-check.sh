#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
#
# m1-acceptance.sh 的判定测试（seg4b I6）：测试被跳过、没有指标行、模型目录不对时都要报失败。
# 用法：scripts/tests/m1-acceptance-check.sh。兼容 bash 3.2。
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
SCRIPT="$ROOT/scripts/m1-acceptance.sh"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
failures=0

expect() {
  local want=$1 name=$2; shift 2
  "$@" >"$WORK/out.txt" 2>&1
  local got=$?
  if [ "$want" = ok ] && [ "$got" -eq 0 ]; then echo "通过：$name"; return; fi
  if [ "$want" = fail ] && [ "$got" -ne 0 ]; then echo "通过：$name"; return; fi
  echo "失败：$name（退出码 $got）"; sed 's/^/    /' "$WORK/out.txt"
  failures=$((failures + 1))
}

cat >"$WORK/pass.log" <<'LOG'
Test Case '-[AudiowrightTests.M1AcceptanceTests testImportRenderExportWholeBook]' started.
M1-METRIC acceptance 导入 0.5 s，渲染 3000.0 s，导出 60.0 s
Test Case '-[AudiowrightTests.M1AcceptanceTests testImportRenderExportWholeBook]' passed (3100.000 seconds).
	 Executed 1 test, with 0 failures (0 unexpected) in 3100.000 (3100.001) seconds
** TEST SUCCEEDED **
LOG

cat >"$WORK/skipped.log" <<'LOG'
Test Case '-[AudiowrightTests.M1AcceptanceTests testImportRenderExportWholeBook]' started.
AudiowrightTests/M1AcceptanceTests.swift:42: -[AudiowrightTests.M1AcceptanceTests testImportRenderExportWholeBook] : Test skipped - M1 验收只在 AW_ACCEPTANCE=1 时跑
Test Case '-[AudiowrightTests.M1AcceptanceTests testImportRenderExportWholeBook]' skipped (0.001 seconds).
	 Executed 1 test, with 1 test skipped and 0 failures (0 unexpected) in 0.001 (0.002) seconds
** TEST SUCCEEDED **
LOG

grep -v "M1-METRIC" "$WORK/pass.log" >"$WORK/nometric.log"
grep -v "Executed 1 test" "$WORK/pass.log" >"$WORK/noexec.log"
sed 's/SUCCEEDED/FAILED/' "$WORK/pass.log" >"$WORK/failed.log"

expect ok "正常通过的日志判为通过" "$SCRIPT" --check-log "$WORK/pass.log"
expect fail "测试被跳过（XCTSkip）判为失败" "$SCRIPT" --check-log "$WORK/skipped.log"
expect fail "没有 M1-METRIC 指标行判为失败" "$SCRIPT" --check-log "$WORK/nometric.log"
expect fail "没跑到 1 个测试判为失败" "$SCRIPT" --check-log "$WORK/noexec.log"
expect fail "TEST FAILED 判为失败" "$SCRIPT" --check-log "$WORK/failed.log"
expect fail "日志不存在判为失败" "$SCRIPT" --check-log "$WORK/none.log"
expect fail "AW_MODELS_DIR 指向没有模型的目录时直接失败" env AW_MODELS_DIR="$WORK/no-models" "$SCRIPT" --skip-core
mkdir -p "$WORK/empty-hub"
expect fail "模型目录存在但缺 CustomVoice 模型时直接失败" env AW_MODELS_DIR="$WORK/empty-hub" "$SCRIPT" --skip-core

if [ "$failures" -gt 0 ]; then echo "共 $failures 项失败"; exit 1; fi
echo "全部通过"
