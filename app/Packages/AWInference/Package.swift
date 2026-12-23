// swift-tools-version: 6.0
// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import PackageDescription

// 纯 Swift 的推理服务包：接口类型、工作进程协议、调度者；不依赖 MLX。
let package = Package(
    name: "AWInference",
    platforms: [.macOS(.v14)],
    products: [
        .library(name: "AWInferenceProtocol", targets: ["AWInferenceProtocol"]),
        .library(name: "AWWorkerProtocol", targets: ["AWWorkerProtocol"]),
        .library(name: "AWInference", targets: ["AWInference"]),
        .executable(name: "aw-fake-tts-worker", targets: ["aw-fake-tts-worker"]),
    ],
    targets: [
        .target(name: "AWInferenceProtocol"),
        .target(name: "AWWorkerProtocol", dependencies: ["AWInferenceProtocol"]),
        .target(name: "AWInference", dependencies: ["AWInferenceProtocol", "AWWorkerProtocol"]),
        .executableTarget(name: "aw-fake-tts-worker", dependencies: ["AWInference", "AWInferenceProtocol"]),
        .testTarget(name: "AWInferenceTests", dependencies: ["AWInference", "aw-fake-tts-worker"]),
    ]
)
