// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import MLX
import MLXAudioCore
import MLXAudioTTS
import AWInference
import AWInferenceProtocol
import AWWorkerProtocol

/// MLX 后端：Qwen3-TTS 预设音色、参考录音克隆和声音设计。
///
/// 模型对象不是 Sendable，这里用 `@unchecked Sendable` 包住：
/// WorkerLoop 保证同一时间只有一个合成，模型不会被并发访问。
final class MLXSpeechSynthesizer: SpeechSynthesizer, @unchecked Sendable {
    /// 每生成这么多秒的音频解码一小块；整句一次解码峰值内存会翻几倍。
    static let streamingInterval = 0.8

    private let model: Qwen3TTSModel
    private let modelID: ModelID

    /// 上游以对象身份缓存声纹与音频编码。只复用上一段相同的录音，文字稿和语言每次重新传入。
    private var lastReference: (pcm: Data, audio: MaterializedArray)?

    var sampleRate: Int { model.sampleRate }

    private init(model: Qwen3TTSModel, modelID: ModelID) {
        self.modelID = modelID
        self.model = model
    }

    /// 从本地模型目录加载；目录里不是 Qwen3-TTS 模型时抛 modelLoadFailed。
    static func load(directory: URL, modelID: ModelID) async throws -> any SpeechSynthesizer {
        // 上游遇到同名普通文件会尝试删除模型目录，先拦住损坏的快照。
        var isDirectory: ObjCBool = false
        let tokenizer = directory.appendingPathComponent("speech_tokenizer")
        guard FileManager.default.fileExists(atPath: tokenizer.path, isDirectory: &isDirectory), isDirectory.boolValue else {
            throw InferenceError(.modelLoadFailed, "\(modelID.rawValue) 缺少 speech_tokenizer 目录")
        }
        let qwen = try await Qwen3TTSModel.fromModelDirectory(directory)
        guard qwen.sampleRate == SynthesisRequest.referenceSampleRate else {
            throw InferenceError(.modelLoadFailed, "\(modelID.rawValue) 采样率不是 24 kHz")
        }
        return MLXSpeechSynthesizer(model: qwen, modelID: modelID)
    }

    /// 固定种子、按 0.8 秒小块流式解码，拼成整句。有情绪指令时按 CustomVoice 约定拼进 voice。
    ///
    /// 取消：GenerationDrain 把取消转给流，上游生产者在下一个生成步开头退出（一个流式块之内）；
    /// 并且等生产者任务真正结束才返回，模型不会与下一句并发使用。
    func synthesize(_ job: WorkerJob, firstAudio: @escaping FirstAudio) async throws -> [Float] {
        try Task.checkCancellation()
        let conditioning = try prepareClone(job)
        try Task.checkCancellation()
        return try await GenerationDrain.collect(into: [Float]()) {
            self.makeStream(job, conditioning: conditioning)
        } reduce: { samples, event in
            guard case .audio(let chunk) = event else { return }
            let block = chunk.asArray(Float.self)
            if samples.isEmpty && !block.isEmpty { await firstAudio() }
            samples += block
        }
    }

    private typealias Conditioning = Qwen3TTSModel.Qwen3TTSReferenceConditioning

    /// 显式准备克隆条件，缺少语音编码器时上游会抛错，避免丢失文字稿。
    private func prepareClone(_ job: WorkerJob) throws -> Conditioning? {
        guard modelID.isBase else { return nil }
        guard let pcm = job.referencePCM, let text = job.referenceText else {
            throw InferenceError(.invalidRequest, "克隆缺少参考录音或文字稿")
        }
        let audio: MaterializedArray
        if let lastReference, lastReference.pcm == pcm {
            audio = lastReference.audio
        } else {
            // Apple Silicon 与协议均为小端。WorkerLoop 已校验长度、对齐和有限性。
            audio = MLXArray(pcm, dtype: .float32).materialized()
            lastReference = (pcm, audio)
        }
        let conditioning = try model.prepareReferenceConditioning(refAudio: audio, refText: text, language: job.language)
        guard conditioning.speakerEmbedding != nil, conditioning.referenceSpeechCodes.size > 0 else {
            throw InferenceError(.synthesisFailed, "未能提取参考录音的声纹或语音编码")
        }
        return conditioning
    }

    /// 在固定种子的作用域里创建流：上游生产者 Task 会继承这里的任务局部随机状态。
    private func makeStream(_ job: WorkerJob, conditioning: Conditioning?) -> AsyncThrowingStream<AudioGeneration, Error> {
        let model = self.model
        return withRandomState(MLXRandom.RandomState(seed: job.seed)) {
            if let conditioning {
                return model.generateStream(
                    text: job.text, conditioning: conditioning,
                    generationParameters: model.defaultGenerationParameters,
                    streamingInterval: Self.streamingInterval)
            }
            let voice = modelID == .voiceDesign17B
                ? job.designPrompt
                : CustomVoicePrompt.voice(speaker: job.voice, instruct: job.instruct)
            return model.generateStream(
                text: job.text, voice: voice, refAudio: nil, refText: nil, language: job.language,
                generationParameters: model.defaultGenerationParameters,
                streamingInterval: Self.streamingInterval)
        }
    }
}
