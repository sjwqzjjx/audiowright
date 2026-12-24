// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import XCTest
@testable import Audiowright

/// 本机构建版的凭据：选角 Key 存文件、不再问钥匙串，付费云端凭据仍在钥匙串。钥匙串用内存版代替。
final class LocalCredentialStoreTests: XCTestCase {
    /// 记录读了几次；可以模拟删不掉。
    private final class FakeKeychain: CredentialStore, @unchecked Sendable {
        let inner: MemoryCredentialStore
        var reads = 0
        var refusesDelete = false
        init(_ values: [String: String] = [:]) { inner = MemoryCredentialStore(values) }
        func getSecret(name: String) -> String? {
            reads += 1
            return inner.getSecret(name: name)
        }
        func setSecret(_ value: String, name: String) throws { try inner.setSecret(value, name: name) }
        func deleteSecret(name: String) throws {
            if refusesDelete { throw KeychainSecretStore.KeychainError(status: errSecInvalidOwnerEdit, action: "删除") }
            try inner.deleteSecret(name: name)
        }
    }

    private var tmp: TempDir!
    private var file: URL { tmp.url.appendingPathComponent("sub/credentials.json") }
    private let key = CredentialName.openAIKey

    override func setUpWithError() throws { tmp = try TempDir("aw-credentials") }
    override func tearDown() { tmp = nil }

    func testSavedKeyNeverTouchesKeychainAcrossLaunches() throws {
        let keychain = FakeKeychain()
        try LocalCredentialStore(fileURL: file, keychain: keychain).setSecret(" abc \n", name: key)
        let next = LocalCredentialStore(fileURL: file, keychain: keychain)
        XCTAssertEqual(next.getSecret(name: key), "abc")
        XCTAssertEqual(keychain.reads, 0)
        XCTAssertNil(keychain.inner.getSecret(name: key))
    }

    func testFileIsPrivateAfterEveryWrite() throws {
        let store = LocalCredentialStore(fileURL: file, keychain: FakeKeychain())
        for value in ["one", "two"] {
            try store.setSecret(value, name: key)
            let mode = try FileManager.default.attributesOfItem(atPath: file.path)[.posixPermissions] as? Int
            XCTAssertEqual(mode, 0o600)
        }
        let names = try FileManager.default.contentsOfDirectory(atPath: file.deletingLastPathComponent().path)
        XCTAssertEqual(names, ["credentials.json"], "不能留下临时文件")
    }

    func testExistingKeychainKeyIsReadOnlyOnce() {
        let keychain = FakeKeychain([key: "old"])
        XCTAssertEqual(LocalCredentialStore(fileURL: file, keychain: keychain).getSecret(name: key), "old")
        XCTAssertEqual(LocalCredentialStore(fileURL: file, keychain: keychain).getSecret(name: key), "old")
        XCTAssertEqual(keychain.reads, 1)
    }

    func testClearedKeyDoesNotComeBackFromKeychain() throws {
        let keychain = FakeKeychain([key: "old"])
        keychain.refusesDelete = true
        let store = LocalCredentialStore(fileURL: file, keychain: keychain)
        XCTAssertEqual(store.getSecret(name: key), "old")
        XCTAssertThrowsError(try store.deleteSecret(name: key)) {
            XCTAssertTrue($0 is LocalCredentialStore.LeftoverError)
        }
        XCTAssertNil(store.getSecret(name: key))
        XCTAssertFalse(try String(contentsOf: file, encoding: .utf8).contains("old"))
    }

    func testPaidCloudCredentialsStayInKeychain() throws {
        let keychain = FakeKeychain()
        let store = LocalCredentialStore(fileURL: file, keychain: keychain)
        try store.setSecret("token", name: CredentialName.volcToken)
        XCTAssertEqual(keychain.inner.getSecret(name: CredentialName.volcToken), "token")
        XCTAssertEqual(store.getSecret(name: CredentialName.volcToken), "token")
        XCTAssertFalse(FileManager.default.fileExists(atPath: file.path))
    }

    func testSignedBuildsKeepUsingKeychain() {
        XCTAssertTrue(CredentialStores.live(teamID: "TEAM123456") is KeychainSecretStore)
        XCTAssertTrue(CredentialStores.live(teamID: nil) is LocalCredentialStore)
    }
}
