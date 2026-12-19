// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import AWInferenceProtocol
import AWWorkerProtocol

/// 一次生成的结果。
public struct LlmGeneration: Sendable, Equatable {
    public var text: String
    public var promptTokens: Int
    public var outputTokens: Int

    public init(text: String, promptTokens: Int, outputTokens: Int) {
        self.text = text
        self.promptTokens = promptTokens
        self.outputTokens = outputTokens
    }
}

/// LLM 工作进程里的 JSON 约束生成器。生产环境是 MLX 实现，测试用假的。
public protocol JsonGenerator: Sendable {
    /// 协作式取消：任务被取消时抛 CancellationError。抛 InferenceError 时原样上报。
    func generate(_ job: LlmJob) async throws -> LlmGeneration
}

public typealias LlmLoader = @Sendable (_ directory: URL, _ modelID: LlmModelID) async throws -> any JsonGenerator
