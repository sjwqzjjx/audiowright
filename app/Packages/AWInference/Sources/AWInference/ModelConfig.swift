// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import AWInferenceProtocol

/// 从模型目录的 config.json 读出的音色和语言名（小写、排序）。
public struct ModelConfig: Sendable, Equatable {
    public var voices: [String]
    public var languages: [String]

    public init(voices: [String], languages: [String]) {
        self.voices = voices
        self.languages = languages
    }

    public static func read(directory: URL, modelID: ModelID? = nil) throws -> ModelConfig {
        let url = directory.appendingPathComponent("config.json")
        let data = try Data(contentsOf: url)
        guard let root = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              let talker = root["talker_config"] as? [String: Any],
              let lang = talker["codec_language_id"] as? [String: Any], !lang.isEmpty
        else {
            throw InferenceError(.modelLoadFailed, "config.json 缺少 talker_config.codec_language_id：\(url.path)")
        }
        let type = root["tts_model_type"] as? String
        if let modelID {
            let expected = modelID.isCustomVoice ? "custom_voice" : (modelID.isBase ? "base" : "voice_design")
            let size = (modelID == .base06B || modelID == .qwen3CustomVoice0_6B) ? "0b6" : "1b7"
            if let type, type != expected {
                throw InferenceError(.modelLoadFailed, "模型类型与 \(modelID.rawValue) 不符：\(url.path)")
            }
            if let actual = root["tts_model_size"] as? String, actual != size {
                throw InferenceError(.modelLoadFailed, "模型大小与 \(modelID.rawValue) 不符：\(url.path)")
            }
        }
        let preset = modelID?.isCustomVoice ?? (type != "base" && type != "voice_design")
        let speakers = talker["spk_id"] as? [String: Any] ?? [:]
        guard !preset || !speakers.isEmpty else {
            throw InferenceError(.modelLoadFailed, "预设音色模型缺少 talker_config.spk_id：\(url.path)")
        }
        return ModelConfig(voices: preset ? speakers.keys.map { $0.lowercased() }.sorted() : [],
                           languages: lang.keys.map { $0.lowercased() }.sorted())
    }
}
