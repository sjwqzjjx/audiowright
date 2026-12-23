#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
#
# 编译 Rust 核心 → 生成 Swift 绑定 → 打包 XCFramework，放进 app/Packages/AWCore。
# 用法：scripts/build-core.sh [debug|release]（默认 release）
#
# 静态库和 Swift 绑定必须成对更新（UniFFI 运行时会校验 checksum），
# 所以先全部生成到临时目录，都成功了才替换到目标位置。
# 兼容 macOS 自带的 bash 3.2。
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PROFILE="${1:-release}"
TARGET="aarch64-apple-darwin"
CORE="$ROOT/core"
PKG="$ROOT/app/Packages/AWCore"
XCF="$PKG/AWCoreFFI.xcframework"
SWIFT_OUT="$PKG/Sources/AWCore"
# 和 Package.swift 的 .macOS(.v14) 保持一致
export MACOSX_DEPLOYMENT_TARGET=14.0

case "$PROFILE" in
  release) PROFILE_FLAG="--release" ;;
  debug)   PROFILE_FLAG="" ;;
  *) echo "未知的 profile：$PROFILE（只支持 debug 或 release）" >&2; exit 2 ;;
esac

# 尊重 CARGO_TARGET_DIR 和 .cargo/config 里的 target-dir
TARGET_DIR="$(cd "$CORE" && cargo metadata --format-version 1 --no-deps \
  | python3 -I -c 'import json,sys;print(json.load(sys.stdin)["target_directory"])')"
LIB="$TARGET_DIR/$TARGET/$PROFILE/libaw_ffi.a"

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

# 把主目录、仓库和 crate 源码的绝对路径换成固定前缀，成品里不留开发机的用户名和目录。
# 只作用于这一次带 --target 的编译，不影响 cargo test / clippy 的缓存。后面的映射优先。
CARGO_HOME_DIR="${CARGO_HOME:-$HOME/.cargo}"
SEP=$'\x1f'
REMAP="--remap-path-prefix=$HOME=/home${SEP}--remap-path-prefix=$CARGO_HOME_DIR=/cargo${SEP}--remap-path-prefix=$ROOT=/audiowright"
REMAP="$REMAP${SEP}--remap-path-prefix=$(rustc --print sysroot)=/rust"
# 目录名里有所用镜像的域名，先取齐依赖再逐个映射。
(cd "$CORE" && cargo fetch --quiet --target "$TARGET")
for dir in "$CARGO_HOME_DIR"/registry/src/*/; do
  [ -d "$dir" ] || continue
  REMAP="$REMAP${SEP}--remap-path-prefix=${dir%/}=/crates"
done
CMAP="-ffile-prefix-map=$HOME=/home -ffile-prefix-map=$CARGO_HOME_DIR=/cargo -ffile-prefix-map=$ROOT=/audiowright"

echo "==> cargo build ($PROFILE)"
# shellcheck disable=SC2086  # PROFILE_FLAG 为空时不能传空字符串参数
(cd "$CORE" && CARGO_ENCODED_RUSTFLAGS="$REMAP" CFLAGS_aarch64_apple_darwin="$CMAP" \
  cargo build -p aw-ffi --target "$TARGET" $PROFILE_FLAG)

echo "==> 生成 Swift 绑定"
(cd "$CORE" && cargo run --quiet -p uniffi-bindgen -- \
  generate --library "$LIB" --language swift --out-dir "$WORK/gen")

mkdir -p "$WORK/headers"
cp "$WORK"/gen/*.h "$WORK/headers/"
cat "$WORK"/gen/*.modulemap > "$WORK/headers/module.modulemap"

echo "==> 打包 XCFramework"
xcodebuild -create-xcframework -library "$LIB" -headers "$WORK/headers" \
  -output "$WORK/AWCoreFFI.xcframework" > /dev/null

echo "==> 替换产物"
mkdir -p "$SWIFT_OUT"
rm -rf "$XCF"
mv "$WORK/AWCoreFFI.xcframework" "$XCF"
cp "$WORK"/gen/*.swift "$SWIFT_OUT/"
echo "==> 完成：$XCF"
