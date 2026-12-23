// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

public struct ServiceConfig: Codable, Sendable, Equatable {
    public var modelsRoot: String
    public var memoryLimitMB: Int
    /// 最大通道数；旧数据缺字段时解码为默认值 2。
    public var maxLanes: Int
    /// 仅影响预设和克隆的自动选择，不压缩可用内存或通道预算。
    public var preferSmall: Bool? = nil

    public init(modelsRoot: String, memoryLimitMB: Int, maxLanes: Int = InferenceSettings.defaultMaxLanes) {
        self.modelsRoot = modelsRoot
        self.memoryLimitMB = memoryLimitMB
        self.maxLanes = maxLanes
    }

    private enum CodingKeys: String, CodingKey { case modelsRoot, memoryLimitMB, maxLanes, preferSmall }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        modelsRoot = try c.decode(String.self, forKey: .modelsRoot)
        memoryLimitMB = try c.decode(Int.self, forKey: .memoryLimitMB)
        preferSmall = try c.decodeIfPresent(Bool.self, forKey: .preferSmall)
        maxLanes = try c.decodeIfPresent(Int.self, forKey: .maxLanes) ?? InferenceSettings.defaultMaxLanes
    }
}

public struct SynthesisRequest: Codable, Sendable, Equatable {
    public var id: String
    public var text: String
    public var voice: String
    public var language: String
    public var seed: UInt64
    /// nil 时由调度者根据参考录音、设计描述或预设音色自动选档。
    public var model: ModelID?
    /// Qwen3-TTS CustomVoice 的情绪指令（M2）；nil 表示平静。M1 的消息没有这个字段，解码为 nil。
    public var instruct: String?

    /// Base 的参考录音为 24 kHz、单声道、小端 Float32 裸采样，文字稿与录音配对。
    public var referencePCM: Data?
    public var referenceText: String?
    /// VoiceDesign 使用完整描述，保留大小写和逗号。
    public var designPrompt: String?
    /// 前台试听优先于后台渲染。旧客户端没有此字段。
    public var foreground: Bool

    public static let referenceSampleRate = 24_000
    public static let maxReferenceBytes = referenceSampleRate * 30 * MemoryLayout<Float>.size
    public static let maxTextLength = 2000
    public static let maxInstructLength = 200

    public init(id: String, text: String, voice: String, language: String, seed: UInt64, model: ModelID? = nil,
                instruct: String? = nil, referencePCM: Data? = nil, referenceText: String? = nil,
                designPrompt: String? = nil, foreground: Bool = false) {
        self.id = id
        self.text = text
        self.voice = voice
        self.language = language
        self.seed = seed
        self.model = model
        self.instruct = instruct
        self.referencePCM = referencePCM
        self.referenceText = referenceText
        self.designPrompt = designPrompt
        self.foreground = foreground
    }

    private enum CodingKeys: String, CodingKey {
        case id, text, voice, language, seed, model, instruct, referencePCM, referenceText, designPrompt, foreground
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        try self.init(id: c.decode(String.self, forKey: .id),
                      text: c.decode(String.self, forKey: .text),
                      voice: c.decode(String.self, forKey: .voice),
                      language: c.decode(String.self, forKey: .language),
                      seed: c.decode(UInt64.self, forKey: .seed),
                      model: c.decodeIfPresent(ModelID.self, forKey: .model),
                      instruct: c.decodeIfPresent(String.self, forKey: .instruct),
                      referencePCM: c.decodeIfPresent(Data.self, forKey: .referencePCM),
                      referenceText: c.decodeIfPresent(String.self, forKey: .referenceText),
                      designPrompt: c.decodeIfPresent(String.self, forKey: .designPrompt),
                      foreground: c.decodeIfPresent(Bool.self, forKey: .foreground) ?? false)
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
        copy.referenceText = referenceText?.trimmingCharacters(in: .whitespacesAndNewlines)
        copy.designPrompt = designPrompt?.trimmingCharacters(in: .whitespacesAndNewlines)
        if model?.isBase == true || (model == nil && (referencePCM != nil || referenceText != nil)) {
            guard copy.instruct == nil, designPrompt == nil,
                  let referencePCM, let transcript = copy.referenceText,
                  !transcript.isEmpty, transcript.count <= Self.maxTextLength else {
                throw InferenceError(.invalidRequest, "Base 克隆只接受参考音频及对应文字稿（1–\(Self.maxTextLength) 字）")
            }
            try Self.validateReference(referencePCM)
        } else if model == .voiceDesign17B || (model == nil && designPrompt != nil) {
            guard copy.instruct == nil, referencePCM == nil, referenceText == nil,
                  let prompt = copy.designPrompt, !prompt.isEmpty, prompt.count <= Self.maxTextLength else {
                throw InferenceError(.invalidRequest, "声音设计只接受声音描述（1–\(Self.maxTextLength) 字）")
            }
        } else {
            guard referencePCM == nil, referenceText == nil, designPrompt == nil else {
                throw InferenceError(.invalidRequest, "预设音色模型不接受参考音频或声音描述")
            }
        }
        return copy
    }

    private static func validateReference(_ pcm: Data) throws(InferenceError) {
        // 至少留一个完整的 12.5 Hz 编码帧，避免短输入在声纹提取时无法做镜像填充。
        guard pcm.count >= 1_920 * 4, pcm.count <= maxReferenceBytes, pcm.count.isMultiple(of: 4) else {
            throw InferenceError(.invalidRequest, "参考音频须为 24 kHz 单声道 Float32LE，长度为 0.08–30 秒")
        }
        let valid = pcm.withUnsafeBytes { bytes in
            for offset in stride(from: 0, to: bytes.count, by: 4) {
                let bits = bytes.loadUnaligned(fromByteOffset: offset, as: UInt32.self)
                let value = Float(bitPattern: UInt32(littleEndian: bits))
                guard value.isFinite else { return false }
            }
            return true
        }
        guard valid else {
            throw InferenceError(.invalidRequest, "参考音频包含非有限采样")
        }
    }
}

public struct SynthesisMetadata: Codable, Sendable, Equatable {
    public var sampleRate: Int
    public var modelID: ModelID
    public var audioSeconds: Double
    public var generationSeconds: Double
    public var workerPeakMemoryMB: Int
    /// 调度者按实际工作进程加载的快照填写，兼容缺少修订号的旧结果。
    public var modelRevision: String? = nil

    public init(sampleRate: Int, modelID: ModelID, audioSeconds: Double, generationSeconds: Double,
                workerPeakMemoryMB: Int, modelRevision: String? = nil) {
        self.sampleRate = sampleRate
        self.modelID = modelID
        self.audioSeconds = audioSeconds
        self.generationSeconds = generationSeconds
        self.workerPeakMemoryMB = workerPeakMemoryMB
        self.modelRevision = modelRevision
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
    /// 后台合成因内存压力停着的原因；旧服务没有这个字段。
    public var pausedReason: String?

    public init(configured: Bool, modelID: ModelID? = nil, lanes: Int = 0, degradedReason: String? = nil, queued: Int = 0, workers: [WorkerStatus] = [], pausedReason: String? = nil) {
        self.configured = configured
        self.modelID = modelID
        self.lanes = lanes
        self.degradedReason = degradedReason
        self.queued = queued
        self.workers = workers
        self.pausedReason = pausedReason
    }
}
