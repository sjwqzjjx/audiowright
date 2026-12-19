// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

/// 一次 JSON 约束生成请求。schemaJSON 是原样字符串：XGrammar 按书写顺序生成字段，
/// 全链路只当字符串传，不能解析成对象再序列化（会打乱字段顺序）。
public struct LlmRequest: Codable, Sendable, Equatable {
    public var id: String
    public var system: String
    public var user: String
    public var schemaJSON: String
    public var maxTokens: Int
    public var temperature: Double
    public var seed: UInt64
    /// nil 表示按内存上限自动选择。
    public var model: LlmModelID?

    /// system + user + schema 的 UTF-8 总字节数上限（帧头上限 1 MB，留足余量）。
    public static let maxPromptBytes = 256 * 1024
    public static let maxTokensLimit = 8192
    public static let temperatureRange = 0.0...2.0

    public init(id: String, system: String, user: String, schemaJSON: String, maxTokens: Int,
                temperature: Double, seed: UInt64, model: LlmModelID? = nil) {
        self.id = id
        self.system = system
        self.user = user
        self.schemaJSON = schemaJSON
        self.maxTokens = maxTokens
        self.temperature = temperature
        self.seed = seed
        self.model = model
    }

    /// 校验但不改动任何文本；不合法抛 invalidRequest。
    public func validated() throws(InferenceError) -> LlmRequest {
        guard !id.isEmpty else { throw InferenceError(.invalidRequest, "请求 id 不能为空") }
        guard !user.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw InferenceError(.invalidRequest, "user 提示不能为空")
        }
        guard schemaJSON.trimmingCharacters(in: .whitespacesAndNewlines).hasPrefix("{") else {
            throw InferenceError(.invalidRequest, "schemaJSON 必须是 JSON 对象")
        }
        guard (1...Self.maxTokensLimit).contains(maxTokens) else {
            throw InferenceError(.invalidRequest, "maxTokens 必须在 1–\(Self.maxTokensLimit) 之间")
        }
        guard Self.temperatureRange.contains(temperature) else {
            throw InferenceError(.invalidRequest, "temperature 必须在 0–2 之间")
        }
        let bytes = system.utf8.count + user.utf8.count + schemaJSON.utf8.count
        guard bytes <= Self.maxPromptBytes else {
            throw InferenceError(.invalidRequest, "提示与 schema 共 \(bytes) 字节，超过 \(Self.maxPromptBytes) 上限")
        }
        return self
    }
}

public struct LlmMetadata: Codable, Sendable, Equatable {
    public var modelID: LlmModelID
    public var promptTokens: Int
    public var outputTokens: Int
    public var generationSeconds: Double
    public var workerPeakMemoryMB: Int

    public init(modelID: LlmModelID, promptTokens: Int, outputTokens: Int, generationSeconds: Double,
                workerPeakMemoryMB: Int) {
        self.modelID = modelID
        self.promptTokens = promptTokens
        self.outputTokens = outputTokens
        self.generationSeconds = generationSeconds
        self.workerPeakMemoryMB = workerPeakMemoryMB
    }
}

/// 生成结果：text 是符合 schema 的 JSON 字符串。
public struct LlmOutput: Sendable, Equatable {
    public var text: String
    public var metadata: LlmMetadata

    public init(text: String, metadata: LlmMetadata) {
        self.text = text
        self.metadata = metadata
    }
}

public struct LlmWorkerStatus: Codable, Sendable, Equatable {
    public var pid: Int32
    public var modelID: LlmModelID
    public var state: WorkerStatus.State
    public var peakMemoryMB: Int?

    public init(pid: Int32, modelID: LlmModelID, state: WorkerStatus.State, peakMemoryMB: Int? = nil) {
        self.pid = pid
        self.modelID = modelID
        self.state = state
        self.peakMemoryMB = peakMemoryMB
    }
}
