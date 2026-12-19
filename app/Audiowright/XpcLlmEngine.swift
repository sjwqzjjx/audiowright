// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import AWInferenceProtocol
import Foundation

/// 本机 LLM 的一次 JSON 约束生成（LlmClient 实现；测试里用假的）。
protocol LlmCompleting: Sendable {
    func complete(system: String, user: String, schemaJSON: String, maxTokens: Int, temperature: Double,
                  seed: UInt64) async throws(InferenceError) -> LlmOutput
}

extension LlmClient: LlmCompleting {}

/// 把 Rust 的 LlmEngine 接到推理服务里的本机 LLM（经 LlmClient 走 XPC）。
///
/// - 墙钟超时：服务端不限生成时长（maxTokens 兜底），这里按 maxTokens 推算一个上限，
///   到点取消请求（服务端随之停止生成）并报 Unavailable，选角任务据此暂停、可续跑。
/// - 错误映射（段 B 建议）：cancelled → Cancelled；modelNotFound / modelLoadFailed / serviceUnavailable /
///   workerCrashed → Unavailable；generationFailed → InvalidOutput；其余 → Other。
final class XpcLlmEngine: LlmEngine {
    private let client: any LlmCompleting
    private let timeout: @Sendable (UInt32) -> Duration

    init(client: any LlmCompleting, timeout: @escaping @Sendable (UInt32) -> Duration = XpcLlmEngine.wallClock) {
        self.client = client
        self.timeout = timeout
    }

    /// 加载模型最多给 90 秒，生成按每个 token 50 毫秒（≥ 20 token/s）估，最长 15 分钟。
    static func wallClock(maxTokens: UInt32) -> Duration {
        let seconds = 90 + Double(maxTokens) * 0.05
        return .seconds(min(seconds, 15 * 60))
    }

    func completeJson(request: LlmJsonRequest) async throws -> String {
        let limit = timeout(request.maxTokens)
        let client = client
        let maxTokens = Int(min(request.maxTokens, UInt32(LlmRequest.maxTokensLimit)))
        do {
            return try await withThrowingTaskGroup(of: String?.self) { group in
                group.addTask {
                    do {
                        return try await client.complete(
                            system: request.system, user: request.user, schemaJSON: request.schemaJson,
                            maxTokens: maxTokens, temperature: Double(request.temperature),
                            seed: request.seed ?? 0).text
                    } catch let error as InferenceError {
                        throw Self.llmError(from: error)
                    }
                }
                group.addTask {
                    try await Task.sleep(for: limit)
                    return nil
                }
                defer { group.cancelAll() }
                guard let first = try await group.next(), let text = first else {
                    throw LlmError.Unavailable(message: Self.timeoutMessage(limit))
                }
                return text
            }
        } catch let error as LlmError {
            throw error
        } catch is CancellationError {
            throw LlmError.Cancelled
        } catch {
            throw LlmError.Other(message: CoreErrorText.message(error))
        }
    }

    static func timeoutMessage(_ limit: Duration) -> String {
        "本机模型 \(limit.components.seconds) 秒内没有生成完，已取消这一批；可以点“续跑”再试，或在设置里改用 OpenAI 兼容接口"
    }

    static func llmError(from error: InferenceError) -> LlmError {
        let message = error.message.isEmpty ? XpcTtsEngine.phrase(error.kind) : error.message
        switch error.kind {
        case .cancelled:
            return .Cancelled
        case .modelNotFound, .modelLoadFailed, .serviceUnavailable, .workerCrashed:
            return .Unavailable(message: message)
        case .generationFailed:
            return .InvalidOutput(detail: message)
        case .invalidRequest, .unsupportedVoice, .unsupportedLanguage, .synthesisFailed:
            return .Other(message: message)
        }
    }
}
