#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
#
# 编译 Rust 核心 → 生成 Swift 绑定 → 打包 XCFramework，放进 app/Packages/AWCore。
# 用法：scripts/build-core.sh [debug|release]（默认 release）
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PROFILE="${1:-release}"
TARGET="aarch64-apple-darwin"
CORE="$ROOT/core"
PKG="$ROOT/app/Packages/AWCore"
XCF="$PKG/AWCoreFFI.xcframework"
SWIFT_OUT="$PKG/Sources/AWCore"

case "$PROFILE" in
  release) CARGO_FLAGS=(--release) ;;
  debug)   CARGO_FLAGS=() ;;
  *) echo "未知的 profile：$PROFILE（只支持 debug 或 release）" >&2; exit 2 ;;
esac

LIB="$CORE/target/$TARGET/$PROFILE/libaw_ffi.a"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

echo "==> cargo build ($PROFILE)"
cargo build --manifest-path "$CORE/Cargo.toml" -p aw-ffi --target "$TARGET" "${CARGO_FLAGS[@]}"

echo "==> 生成 Swift 绑定"
(cd "$CORE" && cargo run --quiet -p uniffi-bindgen -- \
  generate --library "$LIB" --language swift --out-dir "$WORK/gen")

mkdir -p "$WORK/headers"
cp "$WORK"/gen/*.h "$WORK/headers/"
cat "$WORK"/gen/*.modulemap > "$WORK/headers/module.modulemap"

echo "==> 打包 XCFramework"
rm -rf "$XCF"
xcodebuild -create-xcframework -library "$LIB" -headers "$WORK/headers" -output "$XCF" > /dev/null

mkdir -p "$SWIFT_OUT"
rm -f "$SWIFT_OUT"/*.swift.generated
cp "$WORK"/gen/*.swift "$SWIFT_OUT/"
echo "==> 完成：$XCF"
ls "$WORK/gen"
