// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

/// 支持的模型。rawValue 是本地目录名。
public enum ModelID: String, Codable, Sendable, CaseIterable {
    case qwen3CustomVoice0_6B = "qwen3-tts-0.6b-customvoice-8bit"
    case qwen3CustomVoice1_7B = "qwen3-tts-1.7b-customvoice-8bit"

    case base06B = "qwen3-tts-0.6b-base-8bit"
    case base17B = "qwen3-tts-1.7b-base-8bit"
    case voiceDesign17B = "qwen3-tts-1.7b-voicedesign-4bit"

    public var isCustomVoice: Bool {
        self == .qwen3CustomVoice0_6B || self == .qwen3CustomVoice1_7B
    }

    public var isBase: Bool { self == .base06B || self == .base17B }

    public var huggingFaceRepo: String {
        switch self {
        case .qwen3CustomVoice0_6B: "mlx-community/Qwen3-TTS-12Hz-0.6B-CustomVoice-8bit"
        case .qwen3CustomVoice1_7B: "mlx-community/Qwen3-TTS-12Hz-1.7B-CustomVoice-8bit"
        case .base06B: "mlx-community/Qwen3-TTS-12Hz-0.6B-Base-8bit"
        case .base17B: "mlx-community/Qwen3-TTS-12Hz-1.7B-Base-8bit"
        case .voiceDesign17B: "mlx-community/Qwen3-TTS-12Hz-1.7B-VoiceDesign-4bit"
        }
    }
}
