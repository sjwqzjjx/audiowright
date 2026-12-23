#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
# 独立测试发布所用的下载和更新策略，不链接主程序和 MLX。
set -euo pipefail
cd "$(dirname "$0")/.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/Sources/Audiowright" "$work/Tests/ReleaseTests"
cp app/Audiowright/Settings/ReleaseDownload.swift app/Audiowright/Settings/ReleaseStorage.swift "$work/Sources/Audiowright/"
cp app/AudiowrightTests/ReleaseDownloadTests.swift app/AudiowrightTests/ReleaseStorageTests.swift "$work/Tests/ReleaseTests/"
cat > "$work/Package.swift" <<'SWIFT'
// swift-tools-version: 6.0
import PackageDescription
let package = Package(name: "ReleaseTests", platforms: [.macOS(.v14)], targets: [
    .target(name: "Audiowright"),
    .testTarget(name: "ReleaseTests", dependencies: ["Audiowright"])
])
SWIFT
swift test --package-path "$work" --disable-sandbox
