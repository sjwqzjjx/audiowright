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
    ///
    /// - maxTokens：1...8192（LlmRequest.maxTokensLimit），超出抛 invalidRequest；system + user + schema 合计 ≤ 256 KB。
    /// - temperature：0...2；≤ 0 走贪心解码。
    /// - 任务取消时服务端同步取消（生成停下后才返回 cancelled）。
    /// - 错误为 InferenceError。段 D 映射到 Rust LlmError 的建议：cancelled → Cancelled；
    ///   modelNotFound / modelLoadFailed / serviceUnavailable / workerCrashed → Unavailable；
    ///   generationFailed → InvalidOutput；其余 → Other。
    func completeJSON(system: String, user: String, schemaJSON: String, maxTokens: Int, temperature: Double,
                      seed: UInt64) async throws(InferenceError) -> String {
        try await complete(system: system, user: user, schemaJSON: schemaJSON, maxTokens: maxTokens,
                           temperature: temperature, seed: seed).text
    }

    /// 同 completeJSON，另外返回元数据（实际使用的模型、token 数、耗时、工作进程峰值内存），给评测和“初稿质量”提示用。
    func complete(system: String, user: String, schemaJSON: String, maxTokens: Int, temperature: Double,
                  seed: UInt64) async throws(InferenceError) -> LlmOutput {
        let request = LlmRequest(id: UUID().uuidString, system: system, user: user, schemaJSON: schemaJSON,
                                 maxTokens: maxTokens, temperature: temperature, seed: seed, model: model)
        return try await client.completeJSON(request)
    }
}
