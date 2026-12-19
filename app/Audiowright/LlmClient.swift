// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWInferenceProtocol
import Foundation

/// App 侧的本机 LLM 客户端：经 InferenceClient 的 XPC 连接调用推理服务的 completeJSON。
/// 段 D 的 XpcLlmEngine（实现 Rust 的 LlmEngine）在它上面做错误映射。
final class LlmClient: Sendable {
    private let client: InferenceClient
    /// nil 表示由服务按内存上限自动选择（4B / 1.7B）。
    private let model: LlmModelID?

    init(client: InferenceClient, model: LlmModelID? = nil) {
        self.client = client
        self.model = model
    }

    /// 一次 JSON 约束生成，返回符合 schemaJSON 的 JSON 字符串。schemaJSON 原样传给约束解码，不做解析。
    /// 任务取消时服务端同步取消；错误为 InferenceError（cancelled、generationFailed、modelNotFound 等）。
    func completeJSON(system: String, user: String, schemaJSON: String, maxTokens: Int, temperature: Double,
                      seed: UInt64) async throws(InferenceError) -> String {
        let request = LlmRequest(id: UUID().uuidString, system: system, user: user, schemaJSON: schemaJSON,
                                 maxTokens: maxTokens, temperature: temperature, seed: seed, model: model)
        return try await client.completeJSON(request).text
    }
}
