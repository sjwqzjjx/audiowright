// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import XCTest
@testable import Audiowright

/// 钥匙串 SecretStore：用独立的测试 service 名，测试前后清理，不碰 App 正式的凭据。
final class KeychainSecretStoreTests: XCTestCase {
    private var store: KeychainSecretStore!
    private let names = ["volc.appid", "volc.access_token", "llm.key"]

    override func setUp() {
        super.setUp()
        store = KeychainSecretStore(service: "com.audiowright.tests.\(UUID().uuidString)")
    }

    override func tearDown() {
        for name in names { try? store.deleteSecret(name: name) }
        super.tearDown()
    }

    func testMissingSecretIsNil() {
        XCTAssertNil(store.getSecret(name: "volc.appid"))
    }

    func testSetGetOverwriteDelete() throws {
        try store.setSecret("first-value", name: "volc.access_token")
        XCTAssertEqual(store.getSecret(name: "volc.access_token"), "first-value")
        try store.setSecret("第二个值", name: "volc.access_token")
        XCTAssertEqual(store.getSecret(name: "volc.access_token"), "第二个值")
        XCTAssertNil(store.getSecret(name: "volc.appid"), "不同名字互不影响")
        try store.deleteSecret(name: "volc.access_token")
        XCTAssertNil(store.getSecret(name: "volc.access_token"))
        // 删除不存在的项不报错
        try store.deleteSecret(name: "volc.access_token")
    }

    func testEmptyValueDeletes() throws {
        try store.setSecret("x", name: "llm.key")
        try store.setSecret("  ", name: "llm.key")
        XCTAssertNil(store.getSecret(name: "llm.key"))
    }

    func testServicesAreIsolated() throws {
        try store.setSecret("only-here", name: "volc.appid")
        let other = KeychainSecretStore(service: "com.audiowright.tests.\(UUID().uuidString)")
        XCTAssertNil(other.getSecret(name: "volc.appid"))
    }

    func testWorksAsRustSecretStore() throws {
        try store.setSecret("abc", name: "volc.appid")
        let erased: any SecretStore = store
        XCTAssertEqual(erased.getSecret(name: "volc.appid"), "abc")
    }

    func testErrorTextHidesSecret() {
        let text = KeychainSecretStore.KeychainError(status: errSecDuplicateItem, action: "保存").localizedDescription
        XCTAssertTrue(text.contains("钥匙串"), text)
        XCTAssertFalse(text.contains("abc"))
    }
}
