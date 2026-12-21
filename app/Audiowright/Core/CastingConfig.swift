// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import AWInference
import AWInferenceProtocol
import Foundation

/// 选角引擎：本机（推理服务里的 Qwen3）或 OpenAI 兼容接口。
enum CastingEngineChoice: String, CaseIterable, Sendable {
    case local
    case openAI = "openai"

    var title: String {
        switch self {
        case .local: "本机模型"
        case .openAI: "OpenAI 兼容接口"
        }
    }
}

/// 按设置和机器档位算出来实际用哪个选角引擎。
struct CastingEngineResolution: Equatable, Sendable {
    let choice: CastingEngineChoice
    /// 本机时用的模型（按推理内存上限：放得下 4B 用 4B，否则 1.7B）。
    let localModel: LlmModelID
    let baseURL: String
    let model: String
    /// 用户没明确选、按档位推荐的结果。
    let recommended: Bool

    /// 只显示主机名（首次发送确认、界面说明）；本机为 nil。
    var host: String? {
        guard choice == .openAI else { return nil }
        return Self.host(of: baseURL)
    }

    /// 发送确认按完整来源（scheme://host:port）比较：换成明文 http 或换端口都要再问。本机为 nil。
    var origin: String? {
        guard choice == .openAI else { return nil }
        return Self.origin(of: baseURL)
    }

    /// 本机 1.7B 只能出初稿。
    var draftQuality: Bool { choice == .local && localModel == .qwen3_1_7B }

    var label: String {
        switch choice {
        case .local: localModel == .qwen3_4B ? "本机 Qwen3 4B" : "本机 Qwen3 1.7B"
        case .openAI: "OpenAI 兼容 · \(host ?? "未配置") · \(model)"
        }
    }

    /// 每批大约耗时（秒），用来在第一批完成前给出粗略的预计用时。
    var secondsPerBatch: Double {
        switch choice {
        case .local: localModel == .qwen3_4B ? 12 : 5
        case .openAI: 15
        }
    }

    static func origin(of url: String) -> String? {
        let trimmed = url.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let parsed = URL(string: trimmed), let host = parsed.host, !host.isEmpty,
              let scheme = parsed.scheme?.lowercased() else { return nil }
        let port = parsed.port ?? (scheme == "https" ? 443 : scheme == "http" ? 80 : 0)
        return "\(scheme)://\(host.lowercased()):\(port)"
    }

    static func host(of url: String) -> String? {
        let trimmed = url.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let host = URL(string: trimmed)?.host, !host.isEmpty else { return nil }
        return host.lowercased()
    }
}

extension AppSettings {
    /// 8 GB 档位：推理内存上限放不下 4B（本机只能用 1.7B）。
    var isSmallMemoryTier: Bool { serviceConfig.memoryLimitMB < MemoryBudget.llm4BThresholdMB }

    /// OpenAI 兼容接口填好了地址和模型（Key 可以没有，例如本机 Ollama）。
    var openAIConfigured: Bool {
        CastingEngineResolution.host(of: openAIBaseURL) != nil
            && !openAIModel.trimmingCharacters(in: .whitespaces).isEmpty
    }

    /// 用户选了就按选的；没选时 8 GB 档位且配好了 OpenAI 兼容就推荐它，否则本机。
    var castingResolution: CastingEngineResolution {
        let local = MemoryBudget.llmPlan(limitMB: serviceConfig.memoryLimitMB)
        let explicit = castingEngine.flatMap(CastingEngineChoice.init(rawValue:))
        let choice = explicit ?? (isSmallMemoryTier && openAIConfigured ? .openAI : .local)
        return CastingEngineResolution(choice: choice, localModel: local,
                                       baseURL: openAIBaseURL.trimmingCharacters(in: .whitespacesAndNewlines),
                                       model: openAIModel.trimmingCharacters(in: .whitespaces),
                                       recommended: explicit == nil)
    }
}

/// 按选角设置造 LlmEngine。
enum CastingEngineFactory {
    enum Failure: LocalizedError {
        case notConfigured
        case noService
        var errorDescription: String? {
            switch self {
            case .notConfigured: "OpenAI 兼容接口还没填好地址和模型，请到设置 › 选角里填写"
            case .noService: "本机推理服务不可用"
            }
        }
    }

    static func make(_ r: CastingEngineResolution, client: InferenceClient?,
                     secrets: any SecretStore) throws -> any LlmEngine {
        switch r.choice {
        case .local:
            guard let client else { throw Failure.noService }
            return XpcLlmEngine(client: LlmClient(client: client, model: r.localModel))
        case .openAI:
            guard r.host != nil, !r.model.isEmpty else { throw Failure.notConfigured }
            let hasKey = secrets.getSecret(name: CredentialName.openAIKey) != nil
            let config = OpenAiCompatConfig(baseUrl: r.baseURL, model: r.model,
                                            apiKeyName: hasKey ? CredentialName.openAIKey : nil,
                                            timeoutMs: 0, reasoningEffort: nil, disableThinking: false)
            return try openaiCompatibleEngine(config: config, secrets: secrets)
        }
    }

    /// “测试连接”：发一个极小的 JSON 请求。成功返回 nil，失败返回中文原因（不含 key）。
    static func probe(_ engine: any LlmEngine) async -> String? {
        let schema = #"{"type":"object","additionalProperties":false,"required":["ok"],"properties":{"ok":{"type":"boolean"}}}"#
        let request = LlmJsonRequest(system: "只输出 JSON。", user: "回答 {\"ok\": true}", schemaName: "probe",
                                     schemaJson: schema, maxTokens: 64, temperature: 0, seed: 1)
        do {
            _ = try await engine.completeJson(request: request)
            return nil
        } catch {
            return CoreErrorText.message(error)
        }
    }
}
