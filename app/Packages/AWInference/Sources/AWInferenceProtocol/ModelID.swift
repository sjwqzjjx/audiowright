// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

/// 支持的模型。rawValue 是本地目录名。
public enum ModelID: String, Codable, Sendable, CaseIterable {
    case qwen3CustomVoice0_6B = "qwen3-tts-0.6b-customvoice-8bit"
    case qwen3CustomVoice1_7B = "qwen3-tts-1.7b-customvoice-8bit"

    public var huggingFaceRepo: String {
        switch self {
        case .qwen3CustomVoice0_6B: "mlx-community/Qwen3-TTS-12Hz-0.6B-CustomVoice-8bit"
        case .qwen3CustomVoice1_7B: "mlx-community/Qwen3-TTS-12Hz-1.7B-CustomVoice-8bit"
        }
    }
}

/// 本机 LLM 模型。rawValue 是对外的标识（状态、元数据里用）。
public enum LlmModelID: String, Codable, Sendable, CaseIterable {
    case qwen3_4B = "qwen3-4b-instruct-2507-4bit"
    case qwen3_1_7B = "qwen3-1.7b-4bit"

    public var huggingFaceRepo: String {
        switch self {
        case .qwen3_4B: "mlx-community/Qwen3-4B-Instruct-2507-4bit"
        case .qwen3_1_7B: "mlx-community/Qwen3-1.7B-4bit"
        }
    }
}
