#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
# 由内到外逐个签名并核对。用法：m7-sign.sh Audiowright.app <身份>
# 身份为 - 时做临时签名加硬化运行时，只供本机验证；否则须是钥匙串里唯一有效的 Developer ID Application。
set -euo pipefail
app=${1:?请指定 App}
identity=${2:?请指定签名身份，本机验证用 -}
root=$(cd "$(dirname "$0")/.." && pwd -P)
entitlements="$root/app/Audiowright.entitlements"
xpc="$app/Contents/XPCServices/InferenceService.xpc"
sparkle="$app/Contents/Frameworks/Sparkle.framework"
fail() { echo "$1" >&2; exit 1; }

if [[ "$identity" == - ]]; then
    team='not set'
    stamp=--timestamp=none
else
    # 身份名里带 Team ID，签完逐个核对，防止混入别家签名的组件。
    [[ "$identity" =~ ^Developer\ ID\ Application:\ .+\ \(([A-Z0-9]{10})\)$ ]] ||
        fail '身份格式应为 Developer ID Application: 名称 (TEAMID)'
    team=${BASH_REMATCH[1]}
    count=$(security find-identity -v -p codesigning | grep -cF "\"$identity\"" || true)
    [[ "$count" == 1 ]] || fail "钥匙串里应当恰好有一个该签名身份，实际 $count 个"
    stamp=--timestamp
fi

# 第二个参数为空表示这个组件不需要任何 entitlement。
sign() {
    local path=$1 plist=${2:-}
    if [[ -n "$plist" ]]; then
        codesign --force --options runtime "$stamp" --entitlements "$plist" --sign "$identity" "$path"
    else
        codesign --force --options runtime "$stamp" --sign "$identity" "$path"
    fi
}

# Sparkle 自带的签名不是本团队的，库校验和公证都不接受。按官方说明由内到外用同一身份重签。
# Downloader.xpc 自带网络权限，须原样保留；其余组件不需要。
if [[ -d "$sparkle" ]]; then
    base="$sparkle/Versions/Current"
    [[ -d "$base" ]] || fail 'Sparkle.framework 缺少 Versions/Current'
    [[ -x "$base/Autoupdate" && -d "$base/Updater.app" ]] || fail 'Sparkle.framework 不完整'
    if [[ -d "$base/XPCServices/Downloader.xpc" ]]; then
        codesign --force --options runtime "$stamp" --preserve-metadata=entitlements \
            --sign "$identity" "$base/XPCServices/Downloader.xpc"
    fi
    if [[ -d "$base/XPCServices/Installer.xpc" ]]; then sign "$base/XPCServices/Installer.xpc"; fi
    sign "$base/Autoupdate"
    sign "$base/Updater.app"
    sign "$sparkle"
fi
# 临时签名没有 Team ID，硬化运行时会拒绝加载包内的库，工作进程在 macOS 26 之前就起不来。
# 只在本机验证用的包里给工作进程放开这一项；正式签名同一团队，不需要也不允许。
local_worker=$(mktemp)
trap 'rm -f "$local_worker"' EXIT
plutil -create xml1 "$local_worker"
plutil -insert 'com\.apple\.security\.cs\.disable-library-validation' -bool YES "$local_worker"
# MLX 用编译好的 metallib，着色器由系统服务编译，CPU 后端的运行时编译没有编入；
# 所以工作进程和 XPC 不需要 JIT、未签名内存或关闭库校验。
for binary in "$app"/Contents/Frameworks/*.dylib "$xpc"/Contents/Frameworks/*.dylib "$xpc/Contents/MacOS/ace-lm" \
        "$xpc/Contents/MacOS/ace-synth" "$xpc/Contents/MacOS/aw-sfx-worker" \
        "$xpc/Contents/MacOS/aw-tts-worker" "$xpc"; do
    [[ -e "$binary" ]] || continue
    if [[ "$identity" == - && "$binary" == "$xpc"/Contents/MacOS/* ]]; then sign "$binary" "$local_worker"; else sign "$binary"; fi
done
sign "$app" "$entitlements"

python3 -I "$root/scripts/m7-check-signature.py" "$app" "$team" "$entitlements"
codesign --verify --deep --strict "$app"
