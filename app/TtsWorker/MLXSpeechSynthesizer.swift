// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import MLX
import MLXAudioCore
import MLXAudioTTS
import AWInference
import AWInferenceProtocol
import AWWorkerProtocol

/// MLX 后端：Qwen3-TTS CustomVoice。
///
/// 模型对象不是 Sendable，这里用 `@unchecked Sendable` 包住：
/// WorkerLoop 保证同一时间只有一个合成，模型不会被并发访问。
final class MLXSpeechSynthesizer: SpeechSynthesizer, @unchecked Sendable {
    /// 每生成这么多秒的音频解码一小块；整句一次解码峰值内存会翻几倍。
    static let streamingInterval = 0.8

    private let model: Qwen3TTSModel

    var sampleRate: Int { model.sampleRate }

    private init(model: Qwen3TTSModel) {
        self.model = model
    }

    /// 从本地模型目录加载；目录里不是 Qwen3-TTS 模型时抛 modelLoadFailed。
    static func load(directory: URL, modelID: ModelID) async throws -> any SpeechSynthesizer {
        let loaded = try await TTS.loadModel(modelRepo: directory.path)
        guard let qwen = loaded as? Qwen3TTSModel else {
            throw InferenceError(.modelLoadFailed,
                                 "\(modelID.rawValue) 不是 Qwen3-TTS 模型：\(String(describing: type(of: loaded)))")
        }
        return MLXSpeechSynthesizer(model: qwen)
    }

    /// 固定种子、按 0.8 秒小块流式解码，拼成整句。有情绪指令时按 CustomVoice 约定拼进 voice。
    func synthesize(_ job: WorkerJob) async throws -> [Float] {
        try Task.checkCancellation()
        // 上游在独立任务中生成，取消流的消费者只会发出取消信号，不能等待生产者退出。
        // 让读取任务独立排空流，生成真正结束才归还模型；超过宽限期由调度者回收整个进程。
        let samples = try await Task { try await self.collectSamples(job) }.value
        try Task.checkCancellation()
        return samples
    }

    private func collectSamples(_ job: WorkerJob) async throws -> [Float] {
        let model = self.model
        let voice = CustomVoicePrompt.voice(speaker: job.voice, instruct: job.instruct)
        return try await withRandomState(MLXRandom.RandomState(seed: job.seed)) {
            var samples = [Float]()
            for try await event in model.generateStream(
                text: job.text, voice: voice, refAudio: nil, refText: nil, language: job.language,
                generationParameters: model.defaultGenerationParameters,
                streamingInterval: Self.streamingInterval) {
                if case .audio(let chunk) = event { samples += chunk.asArray(Float.self) }
            }
            return samples
        }
    }
}
