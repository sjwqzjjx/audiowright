// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

/// 选角用的 OpenAI 兼容接口：设置里填的地址和模型（去掉首尾空白）。选角只走这一种引擎。
struct CastingEndpoint: Equatable, Sendable {
    let baseURL: String
    let model: String

    /// 每批大约耗时（秒），用来在第一批完成前给出粗略的预计用时。
    static let secondsPerBatch: Double = 15

    init(baseURL: String, model: String) {
        self.baseURL = baseURL.trimmingCharacters(in: .whitespacesAndNewlines)
        self.model = model.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    /// 地址是 http/https 且能解析出主机、模型 id 不为空（Key 可以没有，例如本机 Ollama）。
    /// 不写协议的地址不算配好：否则 origin 为 nil，会跳过“发送前先确认”。
    var configured: Bool { Self.origin(of: baseURL) != nil && !model.isEmpty }

    /// 只显示主机名（首次发送确认、界面说明）；没配好为 nil。
    var host: String? { Self.host(of: baseURL) }

    /// 发送确认按完整来源（scheme://host:port）比较：换成明文 http 或换端口都要再问。没配好为 nil。
    var origin: String? { configured ? Self.origin(of: baseURL) : nil }

    var label: String { "OpenAI 兼容 · \(host ?? "未配置") · \(model.isEmpty ? "未填模型" : model)" }

    /// 只认 http/https。
    static func origin(of url: String) -> String? {
        let trimmed = url.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let parsed = URL(string: trimmed), let host = parsed.host, !host.isEmpty,
              let scheme = parsed.scheme?.lowercased(), scheme == "http" || scheme == "https" else { return nil }
        let port = parsed.port ?? (scheme == "https" ? 443 : 80)
        return "\(scheme)://\(host.lowercased()):\(port)"
    }

    static func host(of url: String) -> String? {
        let trimmed = url.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let host = URL(string: trimmed)?.host, !host.isEmpty else { return nil }
        return host.lowercased()
    }
}

extension AppSettings {
    var castingEndpoint: CastingEndpoint { CastingEndpoint(baseURL: openAIBaseURL, model: openAIModel) }

    /// OpenAI 兼容接口填好了地址和模型。
    var openAIConfigured: Bool { castingEndpoint.configured }
}

/// 按设置里的 OpenAI 兼容接口造 LlmEngine。
enum CastingEngineFactory {
    enum Failure: LocalizedError, Equatable {
        case notConfigured
        var errorDescription: String? {
            switch self {
            case .notConfigured: "选角需要先在设置 › 选角里配置 OpenAI 兼容接口（地址和模型 id）"
            }
        }
    }

    static func make(_ endpoint: CastingEndpoint, secrets: any SecretStore) throws -> any LlmEngine {
        guard endpoint.configured else { throw Failure.notConfigured }
        let hasKey = secrets.getSecret(name: CredentialName.openAIKey) != nil
        let config = OpenAiCompatConfig(baseUrl: endpoint.baseURL, model: endpoint.model,
                                        apiKeyName: hasKey ? CredentialName.openAIKey : nil,
                                        timeoutMs: 0, reasoningEffort: nil, disableThinking: false)
        return try openaiCompatibleEngine(config: config, secrets: secrets)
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
