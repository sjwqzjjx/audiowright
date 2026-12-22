// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import AWInferenceProtocol
import AWWorkerProtocol

/// 首批非空采样已从设备读出；等协议通知发送后再继续消费。
public typealias FirstAudio = @Sendable () async -> Void

/// 工作进程里的合成器。生产环境是 MLX 实现，测试用假的。
public protocol SpeechSynthesizer: Sendable {
    var sampleRate: Int { get }
    /// 协作式取消：任务被取消时抛 CancellationError。
    func synthesize(_ job: WorkerJob, firstAudio: @escaping FirstAudio) async throws -> [Float]
}

/// mlx-audio-swift 的 Qwen3-TTS CustomVoice 把 `voice` 参数解析成 "音色, 指令"
/// （见其 `Qwen3TTSModel.parseCustomVoicePrompt`：按第一个英文逗号切开）。没有指令时只传音色。
public enum CustomVoicePrompt {
    public static func voice(speaker: String, instruct: String?) -> String {
        guard let instruct, !instruct.isEmpty else { return speaker }
        return "\(speaker), \(instruct)"
    }
}

public typealias SynthesizerLoader = @Sendable (_ directory: URL, _ modelID: ModelID) async throws -> any SpeechSynthesizer
