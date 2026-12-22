// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import CryptoKit
import Foundation
import Network
import os

/// 选角用的 OpenAI 兼容接口：设置里填的地址和模型（去掉首尾空白）。选角只走这一种引擎。
struct CastingEndpoint: Equatable, Sendable {
    let baseURL: String
    let model: String
    let lowEffort: Bool

    /// 每批大约耗时（秒），用来在第一批完成前给出粗略的预计用时。
    static let secondsPerBatch: Double = 15

    init(baseURL: String, model: String, lowEffort: Bool = true) {
        self.baseURL = baseURL.trimmingCharacters(in: .whitespacesAndNewlines)
        self.model = model.trimmingCharacters(in: .whitespacesAndNewlines)
        self.lowEffort = lowEffort
    }

    /// 地址是 http/https 且能解析出主机、模型 id 不为空（Key 可以没有，例如本机 Ollama）。
    /// 不写协议的地址不算配好：否则 origin 为 nil，会跳过“发送前先确认”。
    var configured: Bool { Self.origin(of: baseURL) != nil && !model.isEmpty }

    /// 引擎标签的简短主机名。
    var host: String? { Self.host(of: baseURL) }

    /// 发送确认按完整来源（scheme://host:port）比较：换成明文 http 或换端口都要再问。没配好为 nil。
    var origin: String? { configured ? Self.origin(of: baseURL) : nil }

    /// 本机兼容服务与合成共用内存，选角期间要让出本机合成。未配置、回环地址、`localhost` / `*.localhost`
    /// 和本机自己的主机名按本机处理；别的 `.local`（局域网 mDNS，常常是另一台 Mac）和单段主机名按远程。
    var isLocalService: Bool { isLocalService(machineNames: LocalMachineNames.current) }

    /// `machineNames` 是本机自己的主机名（小写、可带或不带 `.local`），测试里可注入。
    func isLocalService(machineNames: Set<String>) -> Bool {
        guard configured, let host else { return true }
        let name = host.trimmingCharacters(in: CharacterSet(charactersIn: "[]."))
        // Network 的 isLoopback 只识别 127.0.0.1，还要覆盖整个 127/8 和 IPv4 映射地址。
        if let ip = IPv4Address(name) { return ip.rawValue.first == 127 || ip == .any }
        if let ip = IPv6Address(name) {
            return ip.isLoopback || ip.isAny || ip.asIPv4?.rawValue.first == 127
        }
        if name == "localhost" || name.hasSuffix(".localhost") { return true }
        let own = Set(machineNames.flatMap(LocalMachineNames.variants))
        return !own.isDisjoint(with: LocalMachineNames.variants(name))
    }
    var label: String { "OpenAI 兼容 · \(host ?? "未配置") · \(model.isEmpty ? "未填模型" : model)" }

    /// 引擎标签也用于选角计划签名。只附加摘要，避免把接口路径或查询参数写入工程。
    var planLabel: String {
        let data = Data("\(baseURL)\n\(model)\n\(lowEffort)".utf8)
        let fingerprint = SHA256.hash(data: data).prefix(12).map { String(format: "%02x", $0) }.joined()
        return "\(label) [\(fingerprint)]"
    }

    /// 只认 http/https。
    static func origin(of url: String) -> String? {
        let trimmed = url.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.contains("\\"), let parsed = URL(string: trimmed),
              parsed.user == nil, parsed.password == nil, parsed.query == nil, parsed.fragment == nil,
              let host = Self.host(of: trimmed), !host.isEmpty,
              let scheme = parsed.scheme?.lowercased(), scheme == "http" || scheme == "https" else { return nil }
        let port = parsed.port ?? (scheme == "https" ? 443 : 80)
        guard (1...65535).contains(port) else { return nil }
        let authority = host.contains(":") ? "[\(host)]" : host
        return "\(scheme)://\(authority):\(port)"
    }

    static func host(of url: String) -> String? {
        let trimmed = url.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let host = URL(string: trimmed)?.host, !host.isEmpty else { return nil }
        return host.lowercased().trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
    }
}

/// 本机自己的主机名，用来判断选角接口是不是就在这台 Mac 上。
/// 完整名单要用 `Host.current().names`（会查 DNS，可能卡几秒），App 启动时在后台 `prefetch`；
/// 主线程只读缓存，还没取到时用 `gethostname`（不查 DNS）的结果。
enum LocalMachineNames {
    private static let cache = OSAllocatedUnfairLock<Set<String>?>(initialState: nil)

    /// 当前可用的本机名：后台取到的完整名单，没取到时为 `quick`。
    static var current: Set<String> { cache.withLock { $0 } ?? quick }

    /// 不查 DNS 的本机名（gethostname）。
    static var quick: Set<String> {
        var buffer = [CChar](repeating: 0, count: 256)
        guard gethostname(&buffer, buffer.count) == 0 else { return [] }
        let bytes = buffer.prefix { $0 != 0 }.map { UInt8(bitPattern: $0) }
        return clean([String(decoding: bytes, as: UTF8.self)])
    }

    /// 在后台取完整名单写进缓存（App 启动时调一次；返回的任务供测试等待）。
    @discardableResult
    static func prefetch() -> Task<Void, Never> {
        // 已经取到就不再查（AppModel 每次创建都会调）
        if cache.withLock({ $0 }) != nil { return Task {} }
        return Task.detached(priority: .utility) {
            let names = clean([ProcessInfo.processInfo.hostName] + Host.current().names).union(quick)
            cache.withLock { $0 = names }
        }
    }

    static func resetForTesting() { cache.withLock { $0 = nil } }

    private static func clean(_ names: [String]) -> Set<String> {
        Set(names.map(normalize).filter { !$0.isEmpty && $0 != "localhost" })
    }

    static func normalize(_ name: String) -> String {
        name.lowercased().trimmingCharacters(in: CharacterSet(charactersIn: "[]."))
    }

    /// 名字本身，以及带 / 不带 `.local` 的另一种写法：本机叫 this-mac.local 时，this-mac 也是它。
    static func variants(_ name: String) -> [String] {
        let base = normalize(name)
        guard !base.isEmpty else { return [] }
        if base.hasSuffix(".local") { return [base, String(base.dropLast(".local".count))] }
        return base.contains(".") ? [base] : [base, base + ".local"]
    }
}

@MainActor
extension CastingConsent {
    /// v1 无法区分单章和整书授权。v2 仅在明确同意整书沿用后写入。
    private static func digest(_ value: String) -> Data { Data(SHA256.hash(data: Data(value.utf8))) }

    private var receiptKey: String {
        "aw.casting.book.v2." + Self.digest(casting.store.url.standardizedFileURL.path).base64EncodedString()
    }

    private var receipt: Data { Self.digest(endpoint.baseURL) + Self.digest(endpoint.model) }

    func isApproved(in defaults: UserDefaults) -> Bool {
        casting.store.castingConsentHost == endpoint.origin && defaults.data(forKey: receiptKey) == receipt
    }

    func remember(in defaults: UserDefaults) { defaults.set(receipt, forKey: receiptKey) }
}

extension AppSettings {
    static let castingLowEffortKey = "aw.casting.openai.lowEffort"

    var castingEndpoint: CastingEndpoint {
        CastingEndpoint(baseURL: openAIBaseURL, model: openAIModel,
                        lowEffort: defaults.object(forKey: Self.castingLowEffortKey) as? Bool ?? true)
    }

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
                                        timeoutMs: 0, reasoningEffort: endpoint.lowEffort ? "low" : nil, disableThinking: false)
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
