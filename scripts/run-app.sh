#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# 启动本地构建的声剧坊 App。
#   scripts/run-app.sh            直接启动已构建的 Release 版
#   scripts/run-app.sh --build    先生成 Rust 绑定并重新构建，退出旧版再启动新版
# 默认模型目录是仓库里的 models/，可用环境变量 AW_MODELS_DIR 换掉；在 App 的“存放位置”里选过的目录优先。
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BUILT_APP="$ROOT/app/.build-xc/Build/Products/Release/Audiowright.app"
RUN_DIR="${AW_RUN_DIR:-/tmp/aw-run}"
MODELS_DIR="${AW_MODELS_DIR:-$ROOT/models}"

if [[ "${1:-}" == "--build" ]]; then
  "$ROOT/scripts/build-core.sh"
  (cd "$ROOT/app" && xcodegen && xcodebuild build -scheme Audiowright -skipMacroValidation \
    -configuration Release -destination 'platform=macOS' -derivedDataPath .build-xc -quiet)
fi

if [[ ! -d "$BUILT_APP" ]]; then
  echo "找不到已构建的 App：$BUILT_APP" >&2
  echo "请先运行：scripts/run-app.sh --build" >&2
  exit 1
fi
if [[ ! -d "$MODELS_DIR" ]]; then
  echo "模型目录不存在：${MODELS_DIR}（可设置 AW_MODELS_DIR）" >&2
  exit 1
fi

app_running() { pgrep -f "$RUN_DIR/Audiowright.app/Contents/MacOS/Audiowright" >/dev/null; }

# 重新构建后要用新版：请正在运行的旧版正常退出（合成进度已在工程里），再启动新的。
if [[ "${1:-}" == "--build" ]] && app_running; then
  echo "正在退出旧版 App…"
  osascript -e 'tell application id "org.audiowright.Audiowright" to quit' || true
  for _ in $(seq 1 40); do
    app_running || break
    sleep 0.5
  done
  if app_running; then
    echo "旧版 App 没有退出，现在用的仍是旧版。请手动退出后运行：scripts/run-app.sh" >&2
    exit 1
  fi
fi

# 没有重新构建时，已在运行就直接切到前台，不覆盖正在运行的那份。
if app_running; then
  osascript -e 'tell application id "org.audiowright.Audiowright" to activate'
  echo "App 已在运行，已切到前台；要换成新构建的版本，请先退出 App 再运行本脚本。"
  exit 0
fi

# 复制一份再启动，避免之后的构建覆盖正在运行的 App。
mkdir -p "$RUN_DIR"
rm -rf "$RUN_DIR/Audiowright.app"
cp -R "$BUILT_APP" "$RUN_DIR/"

open --env "AW_MODELS_DIR=$MODELS_DIR" "$RUN_DIR/Audiowright.app"
echo "已启动：${RUN_DIR}/Audiowright.app（默认模型目录 ${MODELS_DIR}，以“设置 → 存放位置”里选的为准）"
