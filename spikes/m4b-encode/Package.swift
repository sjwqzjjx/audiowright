// swift-tools-version: 6.0
// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import PackageDescription

let package = Package(
    name: "m4b-encode",
    platforms: [.macOS(.v14)],
    targets: [.executableTarget(name: "m4b-encode")]
)
