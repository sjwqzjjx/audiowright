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

/// 调度者 -> 工作进程。
public enum SchedulerToWorker: Codable, Sendable, Equatable {
    case load(modelDir: String, modelID: ModelID)
    case synthesize(WorkerJob)
    /// 回听模式只传本地音频路径和语言，不把朗读稿作为提示词。
    case transcribe(id: String, path: String, language: String)
    case cancel(id: String)
    case shutdown
}

/// 工作进程 -> 调度者。`result` 的 PCM 放在帧负载里。
public enum WorkerToScheduler: Codable, Sendable, Equatable {
    case ready(voices: [String], languages: [String], sampleRate: Int)
    case loadFailed(message: String)
    /// 第一块非空采样已解码，音频仍由 result 一次传回。
    case firstAudio(id: String)
    case transcript(id: String, text: String)
    case result(id: String, metadata: SynthesisMetadata)
    case failed(id: String, error: InferenceError)
}
