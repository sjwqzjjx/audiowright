#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
#
# 用真模型跑推理服务集成测试（只在本地跑）。
# 用法：scripts/test-inference.sh [-only-testing:AudiowrightTests/…]…
# 模型目录默认 <仓库>/models/hub，可用 AW_MODELS_DIR 指定（例如在 git 工作树里指向主仓库的 models/hub）。
# 本机 LLM 测试还需要 scripts/localize-models.sh llm-4b llm-1.7b，缺了只跳过 LLM 测试。
# 日志：app/.build-xc/test.log（结束时显示结尾部分）。兼容 bash 3.2。
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
MODELS="${AW_MODELS_DIR:-$ROOT/models/hub}"
SMALL="$MODELS/models--mlx-community--Qwen3-TTS-12Hz-0.6B-CustomVoice-8bit"
DERIVED="$ROOT/app/.build-xc"
LOG="$DERIVED/test.log"

if ! ls "$SMALL"/snapshots/*/config.json >/dev/null 2>&1; then
  echo "FAIL: $MODELS 里没有 0.6B CustomVoice 模型，先运行 scripts/localize-models.sh" >&2
  exit 1
fi

(cd "$ROOT/app" && xcodegen generate --quiet)
mkdir -p "$DERIVED"

status=0
# TEST_RUNNER_ 前缀的环境变量由 xcodebuild 去掉前缀后传给测试宿主（宿主里看到 AW_MODELS_DIR）
TEST_RUNNER_AW_MODELS_DIR="$MODELS" xcodebuild test \
  -project "$ROOT/app/Audiowright.xcodeproj" -scheme Audiowright \
  -skipMacroValidation -configuration Release -destination 'platform=macOS' \
  -derivedDataPath "$DERIVED" \
  ${1+"$@"} >"$LOG" 2>&1 || status=$?

grep -E "M1-METRIC|M1-INFO|M1-BENCH|M2-METRIC|M2-INFO" "$LOG" || true
tail -n 40 "$LOG"
exit "$status"
