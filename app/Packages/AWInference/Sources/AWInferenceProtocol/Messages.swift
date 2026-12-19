// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

public struct ServiceConfig: Codable, Sendable, Equatable {
    public var modelsRoot: String
    public var memoryLimitMB: Int
    /// 最大通道数；旧数据缺字段时解码为默认值 2。
    public var maxLanes: Int

    public init(modelsRoot: String, memoryLimitMB: Int, maxLanes: Int = InferenceSettings.defaultMaxLanes) {
        self.modelsRoot = modelsRoot
        self.memoryLimitMB = memoryLimitMB
        self.maxLanes = maxLanes
    }

    private enum CodingKeys: String, CodingKey { case modelsRoot, memoryLimitMB, maxLanes }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        modelsRoot = try c.decode(String.self, forKey: .modelsRoot)
        memoryLimitMB = try c.decode(Int.self, forKey: .memoryLimitMB)
        maxLanes = try c.decodeIfPresent(Int.self, forKey: .maxLanes) ?? InferenceSettings.defaultMaxLanes
    }
}

public struct SynthesisRequest: Codable, Sendable, Equatable {
    public var id: String
    public var text: String
    public var voice: String
    public var language: String
    public var seed: UInt64
    /// nil 表示自动选择。
    public var model: ModelID?
    /// Qwen3-TTS CustomVoice 的情绪指令（M2）；nil 表示平静。M1 的消息没有这个字段，解码为 nil。
    public var instruct: String?

    public static let maxTextLength = 2000
    public static let maxInstructLength = 200

    public init(id: String, text: String, voice: String, language: String, seed: UInt64, model: ModelID? = nil,
                instruct: String? = nil) {
        self.id = id
        self.text = text
        self.voice = voice
        self.language = language
        self.seed = seed
        self.model = model
        self.instruct = instruct
    }

    /// 去掉文本和指令首尾空白（空指令变 nil），voice、language 转小写；不合法则抛 invalidRequest。
    public func validated() throws(InferenceError) -> SynthesisRequest {
        guard !id.isEmpty else { throw InferenceError(.invalidRequest, "请求 id 不能为空") }
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { throw InferenceError(.invalidRequest, "文本不能为空") }
        guard trimmed.count <= Self.maxTextLength else {
            throw InferenceError(.invalidRequest, "文本超过 \(Self.maxTextLength) 字上限")
        }
        let instruction = instruct?.trimmingCharacters(in: .whitespacesAndNewlines)
        guard (instruction?.count ?? 0) <= Self.maxInstructLength else {
            throw InferenceError(.invalidRequest, "情绪指令超过 \(Self.maxInstructLength) 字上限")
        }
        var copy = self
        copy.text = trimmed
        copy.instruct = instruction?.isEmpty == false ? instruction : nil
        copy.voice = voice.lowercased()
        copy.language = language.lowercased()
        return copy
    }
}

public struct SynthesisMetadata: Codable, Sendable, Equatable {
    public var sampleRate: Int
    public var modelID: ModelID
    public var audioSeconds: Double
    public var generationSeconds: Double
    public var workerPeakMemoryMB: Int

    public init(sampleRate: Int, modelID: ModelID, audioSeconds: Double, generationSeconds: Double, workerPeakMemoryMB: Int) {
        self.sampleRate = sampleRate
        self.modelID = modelID
        self.audioSeconds = audioSeconds
        self.generationSeconds = generationSeconds
        self.workerPeakMemoryMB = workerPeakMemoryMB
    }
}

public struct WorkerStatus: Codable, Sendable, Equatable {
    public enum State: String, Codable, Sendable { case loading, idle, busy, stopping }

    public var pid: Int32
    public var modelID: ModelID
    public var state: State
    public var peakMemoryMB: Int?

    public init(pid: Int32, modelID: ModelID, state: State, peakMemoryMB: Int? = nil) {
        self.pid = pid
        self.modelID = modelID
        self.state = state
        self.peakMemoryMB = peakMemoryMB
    }
}

/// 合成结果：PCM 为小端 Float32 单声道（App 和调度者共用）。
public struct SynthesisOutput: Sendable {
    public var pcm: Data
    public var metadata: SynthesisMetadata

    public init(pcm: Data, metadata: SynthesisMetadata) {
        self.pcm = pcm
        self.metadata = metadata
    }
}

public struct ServiceStatus: Codable, Sendable, Equatable {
    public var configured: Bool
    public var modelID: ModelID?
    public var lanes: Int
    public var degradedReason: String?
    public var queued: Int
    public var workers: [WorkerStatus]
    /// configure 按内存上限选定的 LLM 模型（找不到任何 LLM 模型时为 nil）。
    public var llmModelID: LlmModelID?
    public var llmDegradedReason: String?
    public var llmQueued: Int
    /// LLM 工作进程（最多一个）。
    public var llmWorker: LlmWorkerStatus?

    public init(configured: Bool, modelID: ModelID? = nil, lanes: Int = 0, degradedReason: String? = nil, queued: Int = 0,
                workers: [WorkerStatus] = [], llmModelID: LlmModelID? = nil, llmDegradedReason: String? = nil,
                llmQueued: Int = 0, llmWorker: LlmWorkerStatus? = nil) {
        self.configured = configured
        self.modelID = modelID
        self.lanes = lanes
        self.degradedReason = degradedReason
        self.queued = queued
        self.workers = workers
        self.llmModelID = llmModelID
        self.llmDegradedReason = llmDegradedReason
        self.llmQueued = llmQueued
        self.llmWorker = llmWorker
    }

    private enum CodingKeys: String, CodingKey {
        case configured, modelID, lanes, degradedReason, queued, workers, llmModelID, llmDegradedReason, llmQueued, llmWorker
    }

    /// M1 的状态 JSON 没有 llm 字段：解码为默认值。
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        configured = try c.decode(Bool.self, forKey: .configured)
        modelID = try c.decodeIfPresent(ModelID.self, forKey: .modelID)
        lanes = try c.decode(Int.self, forKey: .lanes)
        degradedReason = try c.decodeIfPresent(String.self, forKey: .degradedReason)
        queued = try c.decode(Int.self, forKey: .queued)
        workers = try c.decode([WorkerStatus].self, forKey: .workers)
        llmModelID = try c.decodeIfPresent(LlmModelID.self, forKey: .llmModelID)
        llmDegradedReason = try c.decodeIfPresent(String.self, forKey: .llmDegradedReason)
        llmQueued = try c.decodeIfPresent(Int.self, forKey: .llmQueued) ?? 0
        llmWorker = try c.decodeIfPresent(LlmWorkerStatus.self, forKey: .llmWorker)
    }
}
