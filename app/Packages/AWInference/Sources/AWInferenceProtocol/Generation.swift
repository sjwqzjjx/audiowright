// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

public enum GenerationMode: String, Codable, Sendable, CaseIterable {
    case music, soundEffect

    public var seconds: ClosedRange<Int> { self == .music ? 10...60 : 1...30 }
    public var model: String { self == .music ? "ACE-Step 1.5 Turbo" : "MOSS-SoundEffect v2.0 4bit" }
    public var repository: String {
        self == .music ? "Serveurperso/ACE-Step-1.5-GGUF" : "mlx-community/MOSS-SoundEffect-v2.0-4bit"
    }
}

/// 入口仅接受生成参数和可选的本地缓存目录，工具路径和输出路径由服务控制。
public struct GenerationRequest: Codable, Sendable, Equatable {
    public let id: UUID
    public let mode: GenerationMode
    public let prompt: String
    public let seconds: Int
    public let seed: UInt32
    public let modelsRoot: String?

    public init(id: UUID = UUID(), mode: GenerationMode, prompt: String, seconds: Int, seed: UInt32,
                modelsRoot: String? = nil) {
        self.id = id
        self.mode = mode
        self.prompt = prompt.trimmingCharacters(in: .whitespacesAndNewlines)
        self.seconds = seconds
        self.seed = seed
        self.modelsRoot = modelsRoot
    }

    public func validate() throws(InferenceError) {
        guard !prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              prompt.utf8.count <= 1500, !prompt.utf8.contains(0) else {
            throw InferenceError(.invalidRequest, "请输入有效描述，最多 1500 个 UTF-8 字节。")
        }
        guard mode.seconds.contains(seconds) else {
            throw InferenceError(.invalidRequest, "时长应为 \(mode.seconds.lowerBound)–\(mode.seconds.upperBound) 秒。")
        }
        if let modelsRoot, !modelsRoot.hasPrefix("/") || modelsRoot.utf8.contains(0) {
            throw InferenceError(.invalidRequest, "请选择本机模型目录。")
        }
    }
}

public struct GenerationMetadata: Codable, Sendable, Equatable {
    public let modelVersion: String
    public let parameters: String
    public let audioSeconds: Double
    public let wallSeconds: Double
    public let peakMB: Int

    public init(modelVersion: String, parameters: String, audioSeconds: Double, wallSeconds: Double, peakMB: Int) {
        self.modelVersion = modelVersion
        self.parameters = parameters
        self.audioSeconds = audioSeconds
        self.wallSeconds = wallSeconds
        self.peakMB = peakMB
    }
}

public struct GeneratedAudio: Sendable {
    public let wav: Data
    public let metadata: GenerationMetadata

    public init(wav: Data, metadata: GenerationMetadata) {
        self.wav = wav
        self.metadata = metadata
    }
}
