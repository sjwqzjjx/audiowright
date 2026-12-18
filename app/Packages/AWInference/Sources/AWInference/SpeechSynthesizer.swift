// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import AWInferenceProtocol
import AWWorkerProtocol

/// 工作进程里的合成器。生产环境是 MLX 实现，测试用假的。
public protocol SpeechSynthesizer: Sendable {
    var sampleRate: Int { get }
    /// 协作式取消：任务被取消时抛 CancellationError。
    func synthesize(_ job: WorkerJob) async throws -> [Float]
}

public typealias SynthesizerLoader = @Sendable (_ directory: URL, _ modelID: ModelID) async throws -> any SpeechSynthesizer
