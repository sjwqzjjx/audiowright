// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import AWInferenceProtocol

/// 调度者交给工作进程的一次合成任务。
public struct WorkerJob: Codable, Sendable, Equatable {
    public var id: String
    public var text: String
    public var voice: String
    public var language: String
    public var seed: UInt64
    /// 情绪指令；nil 表示平静（旧消息没有这个字段，解码为 nil）。
    public var instruct: String?

    public init(id: String, text: String, voice: String, language: String, seed: UInt64, instruct: String? = nil) {
        self.id = id
        self.text = text
        self.voice = voice
        self.language = language
        self.seed = seed
        self.instruct = instruct
    }
}

/// 调度者交给 LLM 工作进程的一次 JSON 约束生成。schemaJSON 原样传递。
public struct LlmJob: Codable, Sendable, Equatable {
    public var id: String
    public var system: String
    public var user: String
    public var schemaJSON: String
    public var maxTokens: Int
    public var temperature: Double
    public var seed: UInt64

    public init(id: String, system: String, user: String, schemaJSON: String, maxTokens: Int,
                temperature: Double, seed: UInt64) {
        self.id = id
        self.system = system
        self.user = user
        self.schemaJSON = schemaJSON
        self.maxTokens = maxTokens
        self.temperature = temperature
        self.seed = seed
    }
}

/// 调度者 -> 工作进程。
public enum SchedulerToWorker: Codable, Sendable, Equatable {
    case load(modelDir: String, modelID: ModelID)
    case synthesize(WorkerJob)
    /// LLM 工作进程的第一条消息（代替 load）。
    case loadLlm(modelDir: String, modelID: LlmModelID)
    case complete(LlmJob)
    case cancel(id: String)
    case shutdown
}

/// 工作进程 -> 调度者。`result` 的 PCM、`completed` 的 UTF-8 文本放在帧负载里。
public enum WorkerToScheduler: Codable, Sendable, Equatable {
    case ready(voices: [String], languages: [String], sampleRate: Int)
    case loadFailed(message: String)
    case result(id: String, metadata: SynthesisMetadata)
    case completed(id: String, metadata: LlmMetadata)
    case failed(id: String, error: InferenceError)
}
