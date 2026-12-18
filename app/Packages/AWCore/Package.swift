// swift-tools-version: 6.0
// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import PackageDescription

// AWCoreFFI.xcframework 和 Sources/AWCore/awcore.swift 由 scripts/build-core.sh 生成。
let package = Package(
    name: "AWCore",
    platforms: [.macOS(.v14)],
    products: [.library(name: "AWCore", targets: ["AWCore"])],
    targets: [
        .binaryTarget(name: "AWCoreFFI", path: "AWCoreFFI.xcframework"),
        .target(name: "AWCore", dependencies: ["AWCoreFFI"]),
        .testTarget(name: "AWCoreTests", dependencies: ["AWCore"]),
    ]
)
