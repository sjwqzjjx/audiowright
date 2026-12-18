#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
#
# 克隆并编译 acestep.cpp（MIT）到 ~/aw-thirdparty/acestep.cpp。macOS 上自动启用 Metal。
# 用法：spikes/music/build-acestep.sh [commit]
set -euo pipefail

DIR="${AW_THIRDPARTY:-$HOME/aw-thirdparty}/acestep.cpp"
COMMIT="${1:-dea01b490beb0a58dfd6d4b8d37bfb8392236176}"  # 2026-12-14，M0 验证所用版本

if [ ! -d "$DIR/.git" ]; then
  git clone --recurse-submodules https://github.com/ServeurpersoCom/acestep.cpp.git "$DIR"
fi
cd "$DIR"
if [ -n "$COMMIT" ]; then
  git checkout -q "$COMMIT"
  git submodule update --init --recursive
fi
echo "acestep.cpp commit: $(git rev-parse HEAD)"
./buildcpu.sh
ls -la build/ace-server
