// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation
import Security

/// 用系统钥匙串保存云端凭据（火山引擎、云端 LLM 的密钥等）。
///
/// 每个凭据是一条通用密码项：service 固定为本 App 的凭据分组，account 为凭据名（如 `volc.appid`）。
/// 凭据只存在钥匙串里，不写项目文件、不进日志；出错时的文案只含操作名和状态码，不含凭据内容。
/// 实现 AWCore 的 `SecretStore`，Rust 侧需要凭据时按名字回调这里取。
final class KeychainSecretStore: SecretStore {
    /// 钥匙串操作失败。文案不含凭据内容。
    struct KeychainError: LocalizedError {
        let status: OSStatus
        let action: String

        var errorDescription: String? {
            "\(action)钥匙串项失败（OSStatus \(status)）"
        }
    }

    /// App 正式使用的 service 名。测试用别的名字，互不影响。
    static let defaultService = "com.audiowright.credentials"

    let service: String

    init(service: String = KeychainSecretStore.defaultService) {
        self.service = service
    }

    /// 按名字取凭据；没有或读不出来时返回 nil。
    func getSecret(name: String) -> String? {
        var query = baseQuery(name: name)
        query[kSecReturnData as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        var item: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &item) == errSecSuccess,
              let data = item as? Data
        else { return nil }
        return String(data: data, encoding: .utf8)
    }

    /// 保存凭据；值去掉首尾空白后为空，等同于删除。
    func setSecret(_ value: String, name: String) throws {
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            try deleteSecret(name: name)
            return
        }
        let data = Data(trimmed.utf8)
        let update: [String: Any] = [kSecValueData as String: data]
        let status = SecItemUpdate(baseQuery(name: name) as CFDictionary, update as CFDictionary)
        switch status {
        case errSecSuccess:
            return
        case errSecItemNotFound:
            var add = baseQuery(name: name)
            add[kSecValueData as String] = data
            add[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlock
            let added = SecItemAdd(add as CFDictionary, nil)
            guard added == errSecSuccess else { throw KeychainError(status: added, action: "保存") }
        default:
            throw KeychainError(status: status, action: "更新")
        }
    }

    /// 删除凭据；本来就没有也算成功。
    func deleteSecret(name: String) throws {
        let status = SecItemDelete(baseQuery(name: name) as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else {
            throw KeychainError(status: status, action: "删除")
        }
    }

    private func baseQuery(name: String) -> [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: name,
        ]
    }
}
