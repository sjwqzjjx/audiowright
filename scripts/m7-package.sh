#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
# inspect 只读检查。qa 是本地未公证包，用临时签名加硬化运行时，尽量贴近发行版的运行条件。
# distribution 必须显式指定签名身份和公证配置。
set -euo pipefail
mode=${1:?inspect|qa|distribution}
source_app=${2:?请指定构建好的 Audiowright.app}
case "$mode" in inspect|qa|distribution) ;; *) exit 2 ;; esac
[[ -d "$source_app" && ! -L "$source_app" && "$source_app" == *.app ]] || exit 2
source_app=$(cd "$source_app" && pwd -P)
scripts=$(cd "$(dirname "$0")" && pwd -P)
if [[ "$mode" == inspect ]]; then
    exec python3 -I "$scripts/m7-check-bundle.py" "$source_app" structure
fi
out=${3:?请使用新的输出目录}
identity=-
if [[ "$mode" == distribution ]]; then
    [[ "${4:-}" == "Developer ID Application: "* && -n "${5:-}" ]] ||
        { echo '须明确传入 Developer ID Application 身份和 notarytool 配置名' >&2; exit 2; }
    identity=$4
    profile=$5
fi
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
stage="$work/image"
app="$stage/Audiowright.app"
mkdir "$stage"
ditto "$source_app" "$app"
ln -s /Applications "$stage/Applications"
# 调试记录里有源码和目标文件的绝对路径。去掉后原签名失效，随后统一重签。
while IFS= read -r file; do
    if [[ "$(head -c 4 "$file" | xxd -p)" == cffaedfe ]]; then xcrun strip -S -x "$file" 2>/dev/null; fi
done < <(find "$app" -type f -perm +111 -not -path '*/Sparkle.framework/*')
if [[ "$mode" == distribution ]]; then
    python3 -I "$scripts/m7-check-bundle.py" "$app" distribution
else
    python3 -I "$scripts/m7-check-bundle.py" "$app" structure
fi
"$scripts/m7-sign.sh" "$app" "$identity"
mkdir "$out"
out=$(cd "$out" && pwd -P)
label=Audiowright-local-unverified
if [[ "$mode" == distribution ]]; then
    label=Audiowright
    ditto -c -k --keepParent "$app" "$work/notary.zip"
    xcrun notarytool submit "$work/notary.zip" --keychain-profile "$profile" --wait
    xcrun stapler staple "$app"
    xcrun stapler validate "$app"
    spctl --assess --type execute --verbose "$app"
fi
ditto -c -k --keepParent "$app" "$out/$label.zip"
unzip -tq "$out/$label.zip"
hdiutil create -volname Audiowright -srcfolder "$stage" -format UDZO "$out/$label.dmg"
if [[ "$mode" == distribution ]]; then
    codesign --force --timestamp --sign "$identity" "$out/$label.dmg"
    xcrun notarytool submit "$out/$label.dmg" --keychain-profile "$profile" --wait
    xcrun stapler staple "$out/$label.dmg"
    xcrun stapler validate "$out/$label.dmg"
    spctl --assess --type open --context context:primary-signature "$out/$label.dmg"
fi
hdiutil verify "$out/$label.dmg"
(cd "$out" && shasum -a 256 "$label.zip" "$label.dmg" > SHA256SUMS && shasum -a 256 -c SHA256SUMS)
