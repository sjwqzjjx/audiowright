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

    public init(id: String, text: String, voice: String, language: String, seed: UInt64) {
        self.id = id
        self.text = text
        self.voice = voice
        self.language = language
        self.seed = seed
    }
}

/// 调度者 -> 工作进程。
public enum SchedulerToWorker: Codable, Sendable, Equatable {
    case load(modelDir: String, modelID: ModelID)
    case synthesize(WorkerJob)
    case cancel(id: String)
    case shutdown
}

/// 工作进程 -> 调度者。`result` 的 PCM 放在帧负载里。
public enum WorkerToScheduler: Codable, Sendable, Equatable {
    case ready(voices: [String], languages: [String], sampleRate: Int)
    case loadFailed(message: String)
    case result(id: String, metadata: SynthesisMetadata)
    case failed(id: String, error: InferenceError)
}
