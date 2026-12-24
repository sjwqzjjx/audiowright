// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation
import Security

/// 本机构建版的凭据存放处：选角接口的 Key 存在本机文件里（只有当前用户可读写），其余仍在钥匙串。
///
/// 本机构建用临时签名，每次构建身份都变，钥匙串会当成另一个程序，每次都要输密码，点“始终允许”也没用。
/// 有开发者证书的发行版没有这个问题，仍然全部用钥匙串，见 `CredentialStores.live`。
final class LocalCredentialStore: CredentialStore, @unchecked Sendable {
    /// 清除后旧的钥匙串项没能删掉（那一项属于另一次构建的 App）。
    struct LeftoverError: LocalizedError {
        var errorDescription: String? { "Key 已清除，不会再使用；钥匙串里的旧条目没能删除，可以在“钥匙串访问”里手动删掉" }
    }

    static let fileNames: Set<String> = [CredentialName.openAIKey]
    static var defaultFileURL: URL {
        FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("Audiowright/credentials.json")
    }

    private let fileURL: URL
    private let keychain: any CredentialStore
    private let lock = NSLock()

    init(fileURL: URL = LocalCredentialStore.defaultFileURL, keychain: any CredentialStore = KeychainSecretStore()) {
        self.fileURL = fileURL
        self.keychain = keychain
    }

    func isStoredInFile(name: String) -> Bool { Self.fileNames.contains(name) }

    /// 文件里有记录就以文件为准（空串表示已清除）；没有时从钥匙串取一次并存进文件，之后不再问。
    func getSecret(name: String) -> String? {
        guard isStoredInFile(name: name) else { return keychain.getSecret(name: name) }
        return lock.withLock {
            if let value = read()[name] { return value.isEmpty ? nil : value }
            guard let old = keychain.getSecret(name: name) else { return nil }
            // 存不下只是下次还要再问，这次照常使用
            try? write(read().merging([name: old]) { _, new in new })
            return old
        }
    }

    func setSecret(_ value: String, name: String) throws {
        guard isStoredInFile(name: name) else { return try keychain.setSecret(value, name: name) }
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return try deleteSecret(name: name) }
        try lock.withLock { try write(read().merging([name: trimmed]) { _, new in new }) }
    }

    func deleteSecret(name: String) throws {
        guard isStoredInFile(name: name) else { return try keychain.deleteSecret(name: name) }
        try lock.withLock { try write(read().merging([name: ""]) { _, new in new }) }
        do { try keychain.deleteSecret(name: name) } catch { throw LeftoverError() }
    }

    private func read() -> [String: String] {
        guard let data = try? Data(contentsOf: fileURL) else { return [:] }
        return (try? JSONDecoder().decode([String: String].self, from: data)) ?? [:]
    }

    /// 先建好只有本人可读写的临时文件，再整体替换，内容不会有一刻对别的用户可读。
    private func write(_ values: [String: String]) throws {
        let files = FileManager.default
        let directory = fileURL.deletingLastPathComponent()
        try files.createDirectory(at: directory, withIntermediateDirectories: true)
        let temporary = directory.appendingPathComponent(".credentials-\(UUID().uuidString)")
        guard files.createFile(atPath: temporary.path, contents: try JSONEncoder().encode(values),
                               attributes: [.posixPermissions: 0o600])
        else { throw CocoaError(.fileWriteUnknown) }
        guard rename(temporary.path, fileURL.path) == 0 else {
            let code = POSIXErrorCode(rawValue: errno) ?? .EIO
            try? files.removeItem(at: temporary)
            throw POSIXError(code)
        }
    }
}

enum CredentialStores {
    /// 正式运行用哪种：签名带开发者团队编号的用钥匙串，本机构建的临时签名用 `LocalCredentialStore`。
    static func live(teamID: String? = signingTeamID()) -> any CredentialStore {
        teamID == nil ? LocalCredentialStore() : KeychainSecretStore()
    }

    static func signingTeamID() -> String? {
        var code: SecCode?
        var file: SecStaticCode?
        var info: CFDictionary?
        guard SecCodeCopySelf([], &code) == errSecSuccess, let code,
              SecCodeCopyStaticCode(code, [], &file) == errSecSuccess, let file,
              SecCodeCopySigningInformation(file, SecCSFlags(rawValue: kSecCSSigningInformation), &info) == errSecSuccess
        else { return nil }
        return (info as? [String: Any])?[kSecCodeInfoTeamIdentifier as String] as? String
    }
}
