#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
# 在 InferenceService 的构建阶段运行。只复制已编译的本机工具，不下载或改写原件。
# AW_OPTIONAL_TOOLS：
#   auto（默认，本机开发）嵌入摘要已登记的工具；最低系统高于 App 时仍嵌入，但打出 warning。
#   off（发行构建的默认）不嵌入，发行内容不受本机装了什么影响。
#   require（发行时明确要带工具）摘要或最低系统任一不符即失败。
set -euo pipefail
root="$(cd "$(dirname "$0")/../.." && pwd)"
bin="${TARGET_BUILD_DIR:?}/${EXECUTABLE_FOLDER_PATH:?}"
libs="${TARGET_BUILD_DIR}/${FRAMEWORKS_FOLDER_PATH:?}"
ace="${AW_ACE_BUILD:-${AW_THIRDPARTY:-$HOME/aw-thirdparty}/acestep.cpp/build}"
sfx="${AW_SFX_WORKER:-$root/spikes/InferenceSpikes/.build-xc/Build/Products/Release/sfx-spike}"
mkdir -p "$bin"

# 清除上次增量构建留下的可选工具，避免缺依赖时带入旧版本。
rm -f "$bin/ace-lm" "$bin/ace-synth" "$bin/aw-sfx-worker"
for name in ggml ggml-base ggml-metal ggml-cpu ggml-blas; do
    rm -f "$libs/lib$name.1.dylib"
done

sign_tool() {
    /usr/bin/codesign --force --sign "${EXPANDED_CODE_SIGN_IDENTITY:--}" --timestamp=none "$1"
}

copy_ace() {
    local src="$1" dest="$2" rpath="$3" old
    cp -L "$src" "$dest"
    chmod u+w "$dest"
    # CMake 默认写入开发机绝对路径。静态构建不需要改 rpath。
    old="$(otool -l "$dest" | awk '/cmd LC_RPATH/{p=1; next} p && /path /{print $2; p=0}')"
    if [[ -n "$old" && "$old" != "$rpath" ]]; then
        install_name_tool -rpath "$old" "$rpath" "$dest"
    fi
    sign_tool "$dest"
}

mode="${AW_OPTIONAL_TOOLS:-auto}"
case "$mode" in auto|off|require) ;; *) echo "error: AW_OPTIONAL_TOOLS 只能是 auto、off 或 require" >&2; exit 2 ;; esac

# 返回 0 表示可以嵌入。
allowed() {
    local group="$1" folder="$2" message code=0
    message="$(python3 -I "$root/scripts/m7-optional-tools.py" verify "$group" "$folder" \
        "${MACOSX_DEPLOYMENT_TARGET:-14.0}")" || code=$?
    [[ $code == 0 ]] && return 0
    if [[ "$mode" == require ]]; then
        echo "error: $message" >&2
        exit 1
    fi
    if [[ $code == 4 ]]; then
        echo "warning: ${message}。只在本机开发构建里嵌入，不能随发行包分发"
        return 0
    fi
    echo "warning: ${message:-核对失败}，未嵌入"
    return 1
}

missing() {
    if [[ "$mode" == require ]]; then echo "error: 未找到$1" >&2; exit 1; fi
    echo "note: 未找到$1，跳过"
}

if [[ "$mode" == off ]]; then
    echo 'note: 本次构建不带可选生成工具'
    exit 0
fi
if [[ -x "$ace/ace-lm" && -x "$ace/ace-synth" ]]; then
    if allowed ace "$ace"; then
        for lib in "$ace"/libggml*.1.dylib; do
            [[ -f "$lib" ]] || continue
            mkdir -p "$libs"
            copy_ace "$lib" "$libs/${lib##*/}" '@loader_path'
        done
        for name in ace-lm ace-synth; do
            copy_ace "$ace/$name" "$bin/$name" '@executable_path/../Frameworks'
        done
    fi
else
    missing ' ACE-Step 配乐工具'
fi
if [[ -x "$sfx" ]]; then
    if allowed sfx "$(dirname "$sfx")"; then
        cp "$sfx" "$bin/aw-sfx-worker"
        # 兼容库由 m7-embed-swift.sh 放在 XPC 的 Frameworks，原件只会在 ../lib 里找。
        install_name_tool -add_rpath '@executable_path/../Frameworks' "$bin/aw-sfx-worker"
        sign_tool "$bin/aw-sfx-worker"
    fi
else
    missing ' MOSS 音效工具（运行 scripts/build-sfx-tool.sh 编译）'
fi
