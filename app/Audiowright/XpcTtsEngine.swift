// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import AWInferenceProtocol
import Foundation

/// 把 Rust 核心的 TtsEngine 回调接到 XPC 推理服务。
final class XpcTtsEngine: TtsEngine {
    private static let voicePrefix = "qwen3:"
    private let client: InferenceClient

    init(client: InferenceClient) {
        self.client = client
    }

    func synthesize(req: TtsRequest) async throws -> TtsAudio {
        let request = try Self.request(from: req, id: UUID().uuidString)
        do {
            let output = try await client.synthesize(request)
            return try Self.audio(from: output)
        } catch {
            throw Self.engineError(from: error)
        }
    }

    /// 采样率为负或超出 UInt32 时抛 Failed（直接 UInt32(_:) 会 trap，把 App 带崩）。
    static func audio(from output: SynthesisOutput) throws(EngineError) -> TtsAudio {
        let meta = output.metadata
        guard let sampleRate = UInt32(exactly: meta.sampleRate) else {
            throw .Failed(message: "推理服务返回的采样率无效：\(meta.sampleRate)")
        }
        return TtsAudio(sampleRate: sampleRate, modelId: meta.modelID.rawValue, pcmF32le: output.pcm)
    }

    /// voice_id 必须是 `qwen3:<音色>`；model 一律自动选择；情绪指令原样透传（服务端校验长度）。
    static func request(from req: TtsRequest, id: String) throws(EngineError) -> SynthesisRequest {
        guard req.voiceId.hasPrefix(voicePrefix) else {
            throw .Unavailable(message: "不支持的声音：\(req.voiceId)")
        }
        let voice = String(req.voiceId.dropFirst(voicePrefix.count))
        return SynthesisRequest(id: id, text: req.text, voice: voice, language: req.language, seed: req.seed, model: nil,
                                instruct: req.instruct)
    }

    static func engineError(from error: InferenceError) -> EngineError {
        // 推理服务给的 message 已是中文；不拼 kind 的英文名
        let message = error.message.isEmpty ? phrase(error.kind) : error.message
        switch error.kind {
        case .cancelled:
            return .Cancelled
        case .serviceUnavailable, .modelNotFound, .modelLoadFailed, .workerCrashed:
            return .Unavailable(message: message)
        case .invalidRequest, .unsupportedVoice, .unsupportedLanguage, .synthesisFailed:
            return .Failed(message: message)
        case .timedOut:
            // 推理服务已回收进程并重试过一次：渲染器见到 TimedOut 不再重试
            return .TimedOut(message: message)
        }
    }

    /// 服务没给原因时的中文短语。
    static func phrase(_ kind: InferenceError.Kind) -> String {
        switch kind {
        case .cancelled: "已取消"
        case .serviceUnavailable: "推理服务没有启动"
        case .modelNotFound: "找不到模型文件"
        case .modelLoadFailed: "模型加载失败"
        case .workerCrashed: "推理进程意外退出"
        case .invalidRequest: "请求无效"
        case .unsupportedVoice: "不支持这个声音"
        case .unsupportedLanguage: "不支持这种语言"
        case .synthesisFailed: "合成出错"
        case .timedOut: "合成超时"
        }
    }

    private static func engineError(from error: any Error) -> any Error {
        if let error = error as? InferenceError { return engineError(from: error) as EngineError }
        if error is CancellationError { return EngineError.Cancelled }
        return error
    }
}
