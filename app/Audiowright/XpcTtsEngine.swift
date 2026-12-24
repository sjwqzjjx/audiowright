// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import AWInferenceProtocol
import Foundation

/// 把 Rust 核心的 TtsEngine 回调接到 XPC 推理服务。
final class XpcTtsEngine: TtsEngine {
    private static let voicePrefix = "qwen3:"
    private let client: InferenceClient
    private let foreground: Bool
    private let vault: VoiceVault

    init(client: InferenceClient, foreground: Bool = false, vault: VoiceVault = .shared) {
        self.client = client
        self.foreground = foreground
        self.vault = vault
    }

    func synthesize(req: TtsRequest) async throws -> TtsAudio {
        var request = try Self.request(from: req, id: UUID().uuidString, vault: vault)
        request.foreground = foreground
        request.language = Self.modelLanguage(request.language)
        do {
            let output = try await client.synthesize(request)
            if request.referencePCM != nil {
                // 声音库可能在异步合成期间撤销授权。此时不再交给渲染器写成品。
                try vault.checkUsable(req.voiceId)
            }
            return try Self.audio(from: output)
        } catch {
            throw Self.engineError(from: error)
        }
    }

    /// 模型用英文全名表示语言。
    static func modelLanguage(_ code: String) -> String {
        ["zh": "chinese", "en": "english", "ja": "japanese"][code] ?? code
    }

    /// 采样率为负或超出 UInt32 时抛 Failed（直接 UInt32(_:) 会 trap，把 App 带崩）。
    static func audio(from output: SynthesisOutput) throws(EngineError) -> TtsAudio {
        let meta = output.metadata
        guard let sampleRate = UInt32(exactly: meta.sampleRate) else {
            throw .Failed(message: "推理服务返回的采样率无效：\(meta.sampleRate)")
        }
        let revision = meta.modelRevision.map { "@" + $0 } ?? ""
        return TtsAudio(sampleRate: sampleRate, modelId: meta.modelID.rawValue + revision, pcmF32le: output.pcm)
    }

    /// 克隆只从本机声音库加载已授权的精确版本。Base 不接收 CustomVoice 情绪指令。
    static func request(from req: TtsRequest, id: String, vault: VoiceVault = .shared) throws(EngineError) -> SynthesisRequest {
        if req.voiceId.hasPrefix("clone:") {
            do {
                let reference = try vault.reference(for: req.voiceId)
                return SynthesisRequest(id: id, text: req.text, voice: "", language: req.language, seed: req.seed,
                                        referencePCM: reference.pcm, referenceText: reference.transcript)
            } catch VoiceVaultError.offline {
                // 接上磁盘就能继续，暂停渲染，不把每一句都记成失败
                throw .Unavailable(message: VoiceVaultError.offline.localizedDescription)
            } catch {
                throw .Failed(message: error.localizedDescription)
            }
        }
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
