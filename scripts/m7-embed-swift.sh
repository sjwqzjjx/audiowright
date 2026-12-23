#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
# 在 InferenceService 的构建阶段运行：把工作进程要用、旧系统没有的 Swift 兼容库放进 XPC 的 Frameworks。
# Xcode 只替 App 目标做这件事，工作进程是 tool，要自己来。库从当前工具链取得，不下载。
set -euo pipefail
frameworks="${TARGET_BUILD_DIR:?}/${FRAMEWORKS_FOLDER_PATH:?}"
bin="${TARGET_BUILD_DIR}/${EXECUTABLE_FOLDER_PATH:?}"
worker="${BUILT_PRODUCTS_DIR:?}/aw-tts-worker"
[[ -x "$worker" ]] || { echo "error: 找不到 $worker" >&2; exit 1; }
scan=(--scan-executable "$worker")
if [[ -x "$bin/aw-sfx-worker" ]]; then scan+=(--scan-executable "$bin/aw-sfx-worker"); fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# 增量构建时先清掉上次的，依赖没了就不再带。
rm -f "$frameworks"/libswift*.dylib
xcrun swift-stdlib-tool --copy --platform macosx "${scan[@]}" --destination "$work"
for lib in "$work"/*.dylib; do
    [[ -f "$lib" ]] || continue
    dest="$frameworks/${lib##*/}"
    mkdir -p "$frameworks"
    # 只支持 Apple 芯片，去掉其他架构。
    lipo "$lib" -thin arm64 -output "$dest"
    chmod 755 "$dest"
    /usr/bin/codesign --force --sign "${EXPANDED_CODE_SIGN_IDENTITY:--}" --timestamp=none "$dest"
    echo "note: 已嵌入 ${lib##*/}"
done
