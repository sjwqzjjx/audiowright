#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
# 构建用于打包的 App：锁定依赖、去除本机路径、关闭测试支持，默认不带可选生成工具。
# 用法：m7-build.sh <构建目录> [工程名，默认 Audiowright]
# 日常开发仍用 run-app.sh 或 xcodebuild，不受这里的参数影响。
set -euo pipefail
out=${1:?请指定构建目录}
project=${2:-Audiowright}
root=$(cd "$(dirname "$0")/.." && pwd -P)
mkdir -p "$out"
out=$(cd "$out" && pwd -P)
export AW_OPTIONAL_TOOLS="${AW_OPTIONAL_TOOLS:-off}"
# 过程宏被 strip 后在新系统上加载不了，构建脚本会报找不到 crate。
export CARGO_PROFILE_RELEASE_BUILD_OVERRIDE_STRIP="${CARGO_PROFILE_RELEASE_BUILD_OVERRIDE_STRIP:-none}"
"$root/scripts/build-core.sh"
cd "$root/app"
if [[ "$project" == Audiowright ]]; then xcodegen generate; fi
[[ -d "$project.xcodeproj" ]] || { echo "没有 $project.xcodeproj，请先运行 m7-release-project.py" >&2; exit 2; }
# 主目录、仓库和构建目录在成品里换成固定前缀。C 与 Swift 都是后面的映射优先。
maps() {
    local flag=$1 separator=$2 text='$(inherited)' pair
    # Xcode 会把 /private/tmp 写成 /tmp，两种写法都要映射。
    for pair in "$HOME=/home" "$root=/audiowright" "$out=/build" \
            "${root#/private}=/audiowright" "${out#/private}=/build"; do
        text="$text $flag$separator$pair"
    done
    echo "$text"
}
cflags=$(maps -ffile-prefix-map =)
flags=(-project "$project.xcodeproj" -skipMacroValidation -derivedDataPath "$out"
    -onlyUsePackageVersionsFromResolvedFile)
xcodebuild -resolvePackageDependencies "${flags[@]}" -scheme Audiowright
notices=(--checkouts "$out/SourcePackages/checkouts"
    --mlx-audio "${AW_THIRDPARTY:-$HOME/aw-thirdparty}/patched/mlx-audio-swift")
if [[ -n "${AW_SPARKLE_LICENSE:-}" ]]; then
    # 发行版多链接一个 Sparkle，声明写到构建目录，编译后换进包里，不改仓库里的那份。
    python3 -I "$root/scripts/m7-notices.py" "${notices[@]}" --sparkle "$AW_SPARKLE_LICENSE" \
        --output "$out/ThirdPartyNotices.txt"
fi
python3 -I "$root/scripts/m7-notices.py" "${notices[@]}" --check
xcodebuild build "${flags[@]}" -scheme Audiowright -configuration Release -destination 'platform=macOS' \
    ENABLE_TESTABILITY=NO CODE_SIGN_INJECT_BASE_ENTITLEMENTS=NO \
    OTHER_CFLAGS="$cflags" OTHER_CPLUSPLUSFLAGS="$cflags" \
    OTHER_SWIFT_FLAGS="$(maps -file-prefix-map ' ')"
app="$out/Build/Products/Release/Audiowright.app"
if [[ -n "${AW_SPARKLE_LICENSE:-}" ]]; then
    cp "$out/ThirdPartyNotices.txt" "$app/Contents/Resources/ThirdPartyNotices.txt"
    # 换过文件，原签名失效。这里只做临时签名，正式签名由 m7-package.sh 统一处理。
    codesign --force --sign - --timestamp=none --preserve-metadata=entitlements,flags "$app"
fi
echo "$app"
