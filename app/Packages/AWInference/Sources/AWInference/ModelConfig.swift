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

    public static func read(directory: URL) throws -> ModelConfig {
        let url = directory.appendingPathComponent("config.json")
        let data = try Data(contentsOf: url)
        guard let root = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              let talker = root["talker_config"] as? [String: Any],
              let spk = talker["spk_id"] as? [String: Any],
              let lang = talker["codec_language_id"] as? [String: Any]
        else {
            throw InferenceError(.modelLoadFailed, "config.json 缺少 talker_config.spk_id 或 codec_language_id：\(url.path)")
        }
        return ModelConfig(voices: spk.keys.map { $0.lowercased() }.sorted(),
                           languages: lang.keys.map { $0.lowercased() }.sorted())
    }
}
