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
            let meta = output.metadata
            return TtsAudio(sampleRate: UInt32(meta.sampleRate), modelId: meta.modelID.rawValue, pcmF32le: output.pcm)
        } catch {
            throw Self.engineError(from: error)
        }
    }

    /// voice_id 必须是 `qwen3:<音色>`；model 一律自动选择。
    static func request(from req: TtsRequest, id: String) throws(EngineError) -> SynthesisRequest {
        guard req.voiceId.hasPrefix(voicePrefix) else {
            throw .Unavailable(message: "不支持的声音：\(req.voiceId)")
        }
        let voice = String(req.voiceId.dropFirst(voicePrefix.count))
        return SynthesisRequest(id: id, text: req.text, voice: voice, language: req.language, seed: req.seed, model: nil)
    }

    static func engineError(from error: InferenceError) -> EngineError {
        let message = "\(error.kind.rawValue): \(error.message)"
        switch error.kind {
        case .cancelled:
            return .Cancelled
        case .serviceUnavailable, .modelNotFound, .modelLoadFailed, .workerCrashed:
            return .Unavailable(message: message)
        case .invalidRequest, .unsupportedVoice, .unsupportedLanguage, .synthesisFailed:
            return .Failed(message: message)
        }
    }

    private static func engineError(from error: any Error) -> any Error {
        if let error = error as? InferenceError { return engineError(from: error) as EngineError }
        if error is CancellationError { return EngineError.Cancelled }
        return error
    }
}
