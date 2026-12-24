// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

/// 可读写的凭据存放处：正式运行见 `CredentialStores.live`；冒烟和测试用内存版。凭据只在这里，不进项目、日志、诊断包。
protocol CredentialStore: SecretStore {
    func setSecret(_ value: String, name: String) throws
    func deleteSecret(name: String) throws
    /// 存在本机文件里而不是钥匙串（界面照实说明）。
    func isStoredInFile(name: String) -> Bool
}

extension CredentialStore {
    func isStoredInFile(name: String) -> Bool { false }
}

extension KeychainSecretStore: CredentialStore {}

/// 内存里的凭据（界面冒烟、测试）。
final class MemoryCredentialStore: CredentialStore, @unchecked Sendable {
    private let lock = NSLock()
    private var values: [String: String]

    init(_ values: [String: String] = [:]) { self.values = values }

    func getSecret(name: String) -> String? { lock.withLock { values[name] } }

    func setSecret(_ value: String, name: String) throws {
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        lock.withLock { values[name] = trimmed.isEmpty ? nil : trimmed }
    }

    func deleteSecret(name: String) throws { _ = lock.withLock { values.removeValue(forKey: name) } }
}

/// 凭据的名字。
enum CredentialName {
    static let openAIKey = "llm.openai.api_key"
    static let volcAppID = "volc.appid"
    static let volcToken = "volc.access_token"
    static let all = [openAIKey, volcAppID, volcToken]
}
