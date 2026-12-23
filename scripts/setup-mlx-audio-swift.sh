#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
#
# 准备打过补丁的 mlx-audio-swift（MIT）：在 $AW_THIRDPARTY/patched/mlx-audio-swift 克隆固定版本，
# 打上 third_party/patches/mlx-audio-swift/*.patch。spike 和 XPC 工程都以本地路径引用这份副本。
# 补丁并入上游后，删掉补丁、把依赖改回远程 URL 即可。
#
# 用法：scripts/setup-mlx-audio-swift.sh   （可重复运行；成功后打印副本路径）
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
URL="https://github.com/Neywa-Labs/mlx-audio-swift.git"
TAG="v0.2.2"
COMMIT="ea001a10"   # v0.2.2 对应的提交，防止标签被移动
PATCHES="$ROOT/third_party/patches/mlx-audio-swift"
DEST="${AW_THIRDPARTY:-$HOME/aw-thirdparty}/patched/mlx-audio-swift"

if [ ! -d "$DEST/.git" ]; then
  mkdir -p "$(dirname "$DEST")"
  git clone --quiet "$URL" "$DEST" >&2
fi

base="$(git -C "$DEST" rev-parse --verify --quiet "$TAG^{commit}" || true)"
case "$base" in
  "$COMMIT"*) ;;
  *) echo "FAIL: $TAG 指向 ${base:-（不存在）}，应为 $COMMIT" >&2; exit 1 ;;
esac

# 补丁内容的指纹写在副本里；指纹一致且工作区干净就直接用，否则从固定版本重新开始，按文件名顺序打补丁
STAMP="$DEST/.aw-patches.sha256"
want="$(cat "$PATCHES"/*.patch | shasum -a 256 | cut -d' ' -f1)"
if [ "$(cat "$STAMP" 2>/dev/null)" = "$want" ] && git -C "$DEST" diff --quiet HEAD; then
  echo "$DEST"
  exit 0
fi
git -C "$DEST" -c advice.detachedHead=false checkout --quiet --force "$base"
git -C "$DEST" clean -fdq
for p in "$PATCHES"/*.patch; do
  git -C "$DEST" apply --check "$p" || { echo "FAIL: 补丁打不上：$p" >&2; exit 1; }
  git -C "$DEST" apply "$p"
  git -C "$DEST" -c user.name="Audiowright" -c user.email="build@audiowright.invalid" \
    commit --quiet -am "aw: $(basename "$p" .patch)"
done
echo "$want" > "$STAMP"
echo "$DEST"
