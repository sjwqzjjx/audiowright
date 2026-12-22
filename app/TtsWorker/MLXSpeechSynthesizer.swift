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
    ///
    /// 取消：GenerationDrain 把取消转给流，上游生产者在下一个生成步开头退出（一个流式块之内）；
    /// 并且等生产者任务真正结束才返回，模型不会与下一句并发使用。
    func synthesize(_ job: WorkerJob, firstAudio: @escaping FirstAudio) async throws -> [Float] {
        try Task.checkCancellation()
        return try await GenerationDrain.collect(into: [Float]()) {
            self.makeStream(job)
        } reduce: { samples, event in
            guard case .audio(let chunk) = event else { return }
            let block = chunk.asArray(Float.self)
            if samples.isEmpty && !block.isEmpty { await firstAudio() }
            samples += block
        }
    }

    /// 在固定种子的作用域里创建流：上游生产者 Task 会继承这里的任务局部随机状态。
    private func makeStream(_ job: WorkerJob) -> AsyncThrowingStream<AudioGeneration, Error> {
        let model = self.model
        let voice = CustomVoicePrompt.voice(speaker: job.voice, instruct: job.instruct)
        return withRandomState(MLXRandom.RandomState(seed: job.seed)) {
            model.generateStream(
                text: job.text, voice: voice, refAudio: nil, refText: nil, language: job.language,
                generationParameters: model.defaultGenerationParameters,
                streamingInterval: Self.streamingInterval)
        }
    }
}
