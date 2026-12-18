// swift-tools-version: 6.3
// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import PackageDescription

// mlx-audio-swift 用本地打过补丁的副本（scripts/setup-mlx-audio-swift.sh 准备，补丁在 third_party/patches/）。
let env = ProcessInfo.processInfo.environment
let thirdParty = env["AW_THIRDPARTY"] ?? "\(env["HOME"] ?? "")/aw-thirdparty"
let patchedMLXAudio = "\(thirdParty)/patched/mlx-audio-swift"

// M0 推理验证。含 MLX 的目标必须用 xcodebuild 构建（swift build 不编译 Metal shader）。
// mlx-swift-lm 带宏，命令行构建要加 -skipMacroValidation。
let package = Package(
    name: "InferenceSpikes",
    platforms: [.macOS(.v14)],
    products: [
        .executable(name: "tts-spike", targets: ["tts-spike"]),
        .executable(name: "dialogue-spike", targets: ["dialogue-spike"]),
        .executable(name: "sfx-spike", targets: ["sfx-spike"]),
        .executable(name: "llm-json-spike", targets: ["llm-json-spike"]),
        .executable(name: "align-spike", targets: ["align-spike"]),
        .executable(name: "mem-probe", targets: ["mem-probe"]),
        .executable(name: "concurrency-probe", targets: ["concurrency-probe"]),
    ],
    dependencies: [
        .package(path: patchedMLXAudio),
        .package(url: "https://github.com/ml-explore/mlx-swift.git", .upToNextMajor(from: "0.33.0")),
        .package(url: "https://github.com/huggingface/swift-huggingface.git", .upToNextMajor(from: "1.0.1")),
        .package(url: "https://github.com/ml-explore/mlx-swift-lm.git", exact: "3.33.0"),
        .package(url: "https://github.com/huggingface/swift-transformers.git", .upToNextMajor(from: "1.3.0")),
        // MOSS-SoundEffect 的 MLX-Swift 移植（Apache-2.0），固定到验证所用的版本
        .package(url: "https://github.com/xocialize/moss-soundeffect-mlx-swift.git",
                 revision: "e5178ffa6dd0ee07417567ad3caf3884aeda2006"),
    ],
    targets: [
        .target(
            name: "SpikeKit",
            dependencies: [
                .product(name: "MLXAudioCore", package: "mlx-audio-swift"),
                .product(name: "MLX", package: "mlx-swift"),
            ]
        ),
        .executableTarget(
            name: "concurrency-probe",
            dependencies: [
                "SpikeKit",
                .product(name: "MLXAudioTTS", package: "mlx-audio-swift"),
                .product(name: "MLXAudioCore", package: "mlx-audio-swift"),
                .product(name: "MLX", package: "mlx-swift"),
            ]
        ),
        .executableTarget(
            name: "mem-probe",
            dependencies: [
                "SpikeKit",
                .product(name: "MLXAudioTTS", package: "mlx-audio-swift"),
                .product(name: "MLXAudioCore", package: "mlx-audio-swift"),
                .product(name: "MLX", package: "mlx-swift"),
            ]
        ),
        .executableTarget(
            name: "tts-spike",
            dependencies: [
                "SpikeKit",
                .product(name: "MLXAudioTTS", package: "mlx-audio-swift"),
                .product(name: "MLXAudioSTT", package: "mlx-audio-swift"),
                .product(name: "MLXAudioCore", package: "mlx-audio-swift"),
                .product(name: "MLX", package: "mlx-swift"),
                .product(name: "HuggingFace", package: "swift-huggingface"),
            ]
        ),
        .executableTarget(
            name: "dialogue-spike",
            dependencies: [
                "SpikeKit",
                .product(name: "MLXAudioTTS", package: "mlx-audio-swift"),
                .product(name: "MLXAudioCore", package: "mlx-audio-swift"),
                .product(name: "MLX", package: "mlx-swift"),
                .product(name: "HuggingFace", package: "swift-huggingface"),
            ]
        ),
        .executableTarget(
            name: "sfx-spike",
            dependencies: [
                "SpikeKit",
                .product(name: "MossSoundEffectMLX", package: "moss-soundeffect-mlx-swift"),
                .product(name: "MLXAudioCore", package: "mlx-audio-swift"),
                .product(name: "MLX", package: "mlx-swift"),
            ]
        ),
        .executableTarget(
            name: "llm-json-spike",
            dependencies: [
                "SpikeKit",
                .product(name: "MLXLLM", package: "mlx-swift-lm"),
                .product(name: "MLXLMCommon", package: "mlx-swift-lm"),
                .product(name: "MLXHuggingFace", package: "mlx-swift-lm"),
                .product(name: "MLXGuidedGeneration", package: "mlx-swift-lm"),
                .product(name: "HuggingFace", package: "swift-huggingface"),
                .product(name: "Tokenizers", package: "swift-transformers"),
            ]
        ),
        .executableTarget(
            name: "align-spike",
            dependencies: [
                "SpikeKit",
                .product(name: "MLXAudioSTT", package: "mlx-audio-swift"),
                .product(name: "MLXAudioCore", package: "mlx-audio-swift"),
                .product(name: "MLX", package: "mlx-swift"),
            ]
        ),
    ]
)
