#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
#
# M1 验收：10 万字样本导入 → 全书渲染（真推理服务、真模型）→ 导出整本 M4B → AVAsset 核对。
# 跑 AudiowrightTests/M1AcceptanceTests（AW_ACCEPTANCE=1），同时每 5 秒采样 App 测试宿主、
# InferenceService、aw-tts-worker 的内存（RSS 与 top 的 MEM，即物理占用），记录峰值和总用时。
# 用法：scripts/m1-acceptance.sh [--skip-core]
# 输出：app/.build-xc/m1-acceptance.log（测试日志）、m1-acceptance-mem.csv（采样）、成品在 /tmp/aw-m1-acceptance。
# 兼容 bash 3.2。
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
MODELS="$ROOT/models/hub"
DERIVED="$ROOT/app/.build-xc"
LOG="$DERIVED/m1-acceptance.log"
CSV="$DERIVED/m1-acceptance-mem.csv"
OUT="/tmp/aw-m1-acceptance"
APP="$DERIVED/Build/Products/Release/Audiowright.app"
INTERVAL=5

if ! ls "$MODELS"/models--mlx-community--Qwen3-TTS-12Hz-*-CustomVoice-8bit/snapshots/*/config.json >/dev/null 2>&1; then
  echo "FAIL: $MODELS 里没有 CustomVoice 模型，先运行 scripts/localize-models.sh" >&2
  exit 1
fi

started=$(date +%s)
if [ "${1:-}" != "--skip-core" ]; then "$ROOT/scripts/build-core.sh"; fi
(cd "$ROOT/app" && xcodegen generate --quiet)
mkdir -p "$DERIVED"
rm -rf "$OUT"
mkdir -p "$OUT"

# TEST_RUNNER_ 前缀由 xcodebuild 去掉后传给测试宿主
TEST_RUNNER_AW_ACCEPTANCE=1 TEST_RUNNER_AW_MODELS_DIR="$MODELS" TEST_RUNNER_AW_ACCEPTANCE_OUT="$OUT" xcodebuild test \
  -project "$ROOT/app/Audiowright.xcodeproj" -scheme Audiowright \
  -skipMacroValidation -configuration Release -destination 'platform=macOS' \
  -derivedDataPath "$DERIVED" -only-testing:AudiowrightTests/M1AcceptanceTests >"$LOG" 2>&1 &
build_pid=$!

# 把 top 的 MEM（如 512M、1.2G、800K）换成 MB
to_mb() {
  awk -v v="$1" 'BEGIN { n = v + 0; u = substr(v, length(v));
    if (u == "G") n *= 1024; else if (u == "K") n /= 1024; else if (u == "B") n /= 1048576;
    printf "%.0f", n }'
}

# 某类进程（按可执行文件路径匹配）的 RSS 合计（MB）和 top MEM 合计（MB）
sample() {
  local pattern=$1 rss=0 mem=0 pids p v
  pids=$(ps -axo pid=,command= | grep -F "$pattern" | grep -v grep | awk '{print $1}' || true)
  for p in $pids; do
    v=$(ps -o rss= -p "$p" 2>/dev/null | tr -d ' ' || true)
    [ -n "$v" ] && rss=$((rss + v / 1024))
    v=$(top -l 1 -pid "$p" -stats mem 2>/dev/null | tail -n 1 | tr -d ' +-' || true)
    case "$v" in *[0-9]*) mem=$((mem + $(to_mb "$v"))) ;; esac
  done
  echo "$rss $mem"
}

echo "time,host_rss,host_mem,service_rss,service_mem,worker_rss,worker_mem,total_rss,total_mem" >"$CSV"
peak_host=0; peak_service=0; peak_worker=0; peak_total_rss=0; peak_total_mem=0
while kill -0 "$build_pid" 2>/dev/null; do
  read -r hr hm <<<"$(sample "$APP/Contents/MacOS/Audiowright")"
  read -r sr sm <<<"$(sample "InferenceService.xpc/Contents/MacOS/InferenceService")"
  read -r wr wm <<<"$(sample "InferenceService.xpc/Contents/MacOS/aw-tts-worker")"
  tr=$((hr + sr + wr)); tm=$((hm + sm + wm))
  echo "$(date +%s),$hr,$hm,$sr,$sm,$wr,$wm,$tr,$tm" >>"$CSV"
  [ "$hm" -gt "$peak_host" ] && peak_host=$hm
  [ "$sm" -gt "$peak_service" ] && peak_service=$sm
  [ "$wm" -gt "$peak_worker" ] && peak_worker=$wm
  [ "$tr" -gt "$peak_total_rss" ] && peak_total_rss=$tr
  [ "$tm" -gt "$peak_total_mem" ] && peak_total_mem=$tm
  sleep "$INTERVAL"
done
status=0
wait "$build_pid" || status=$?
ended=$(date +%s)

echo "== M1 验收 =="
grep -E "M1-METRIC|M1-INFO" "$LOG" || true
grep -E "error:|failed|skipped" "$LOG" | grep -E "M1Acceptance|XCTAssert|error:" | head -20 || true
grep -E "\*\* TEST (SUCCEEDED|FAILED) \*\*" "$LOG" | tail -n 1 || true
echo "总用时 $(( (ended - started) / 60 )) 分 $(( (ended - started) % 60 )) 秒（含编译）"
echo "峰值内存（top MEM，物理占用，MB）：App 测试宿主 $peak_host，InferenceService $peak_service，工作进程 $peak_worker，三者同时合计峰值 $peak_total_mem"
echo "三者同时合计 RSS 峰值 ${peak_total_rss} MB；采样 $CSV"
exit "$status"
