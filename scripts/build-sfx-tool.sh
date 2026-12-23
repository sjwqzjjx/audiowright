#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
# 编译 MOSS 音效工具（spikes/InferenceSpikes 的 sfx-spike），App 构建时由 embed-generation.sh 嵌入。
# 清理过 spikes 的构建目录后，构建日志会提示“未找到 MOSS 音效工具”，重跑本脚本即可。
# 只用 Package.resolved 锁定的依赖版本。摘要与 release/optional-tools.json 不符时退出码为 3，核对来源后再登记。
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SPIKES="$ROOT/spikes/InferenceSpikes"
OUT="$SPIKES/.build-xc/Build/Products/Release"
PATCHED="${AW_THIRDPARTY:-$HOME/aw-thirdparty}/patched/mlx-audio-swift"

if [[ ! -d "$PATCHED" ]]; then
  echo "缺少打过补丁的 mlx-audio-swift，请先运行 scripts/setup-mlx-audio-swift.sh" >&2
  exit 1
fi

(cd "$SPIKES" && xcodebuild build -scheme sfx-spike -configuration Release -destination 'platform=macOS,arch=arm64' \
  -derivedDataPath .build-xc -skipMacroValidation -onlyUsePackageVersionsFromResolvedFile -quiet)

code=0
python3 -I "$ROOT/scripts/m7-optional-tools.py" verify sfx "$OUT" || code=$?
if [[ $code != 0 ]]; then
  echo "工具已编译，但还不能嵌入：$OUT/sfx-spike" >&2
  echo "核对源码和依赖没有意外改动后，用 python3 scripts/m7-optional-tools.py record sfx \"$OUT\" 登记。" >&2
  exit "$code"
fi
echo "已就绪：$OUT/sfx-spike"
