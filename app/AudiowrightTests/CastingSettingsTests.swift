// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import XCTest
@testable import Audiowright

@MainActor
final class CastingSettingsTests: XCTestCase {
    private var suiteName = ""
    private var defaults: UserDefaults!

    override func setUp() async throws {
        suiteName = "aw-test-\(UUID().uuidString)"
        defaults = UserDefaults(suiteName: suiteName)
    }

    override func tearDown() async throws {
        defaults.removePersistentDomain(forName: suiteName)
    }

    func testNewSettingsDefaultsAndPersist() {
        let s = AppSettings(defaults: defaults)
        XCTAssertEqual(s.volcCluster, "volcano_tts")
        XCTAssertEqual(s.volcPriceMicro, volcDefaultPriceMicroYuanPer10kChars())
        XCTAssertFalse(s.localOnly)
        XCTAssertNil(s.cloudSpendLimitMicro)
        s.openAIBaseURL = "https://llm.example.com/v1"
        s.openAIModel = "m"
        s.localOnly = true
        s.volcPriceMicro = 7_000_000
        s.cloudSpendLimitMicro = 20_000_000
        let again = AppSettings(defaults: defaults)
        XCTAssertEqual(again.openAIBaseURL, "https://llm.example.com/v1")
        XCTAssertTrue(again.localOnly)
        XCTAssertEqual(again.volcPriceMicro, 7_000_000)
        XCTAssertEqual(again.cloudSpendLimitMicro, 20_000_000)
    }

    func testEndpointUnconfiguredByDefault() {
        let s = AppSettings(defaults: defaults)
        let e = s.castingEndpoint
        XCTAssertFalse(e.configured)
        XCTAssertFalse(s.openAIConfigured)
        XCTAssertNil(e.host)
        XCTAssertNil(e.origin, "没配好没有来源")
        s.openAIBaseURL = "https://llm.example.com/v1"
        XCTAssertFalse(s.castingEndpoint.configured, "只填地址不填模型还不能用")
    }

    func testEndpointTrimsAndNormalizes() {
        let s = AppSettings(defaults: defaults)
        s.openAIBaseURL = " https://LLM.Example.com/v1 "
        s.openAIModel = " some-model "
        let e = s.castingEndpoint
        XCTAssertTrue(e.configured)
        XCTAssertTrue(s.openAIConfigured)
        XCTAssertEqual(e.baseURL, "https://LLM.Example.com/v1")
        XCTAssertEqual(e.model, "some-model")
        XCTAssertEqual(e.host, "llm.example.com")
        XCTAssertEqual(e.origin, "https://llm.example.com:443")
        XCTAssertEqual(e.label, "OpenAI 兼容 · llm.example.com · some-model")
    }

    /// 旧版本存过“本机模型”的选择：读出来也不再影响选角（只有 OpenAI 兼容接口）。
    func testLegacyLocalEngineChoiceIsIgnored() {
        defaults.set("local", forKey: "aw.casting.engine")
        let s = AppSettings(defaults: defaults)
        s.openAIBaseURL = "https://llm.example.com/v1"
        s.openAIModel = "m"
        XCTAssertTrue(s.castingEndpoint.configured)
        XCTAssertEqual(s.castingEndpoint.host, "llm.example.com")
    }

    func testHostExtraction() {
        XCTAssertEqual(CastingEndpoint.host(of: "http://a.b.c:8080/v1"), "a.b.c")
        XCTAssertNil(CastingEndpoint.host(of: "not a url"))
        XCTAssertNil(CastingEndpoint.host(of: ""))
        XCTAssertEqual(CastingEndpoint.origin(of: "http://a.b.c:8080/v1"), "http://a.b.c:8080")
    }

    /// 没写协议或不是 http/https 的地址不算配好。
    func testEndpointRequiresHttpScheme() {
        for url in ["//llm.example.com/v1", "ftp://llm.example.com/v1", "llm.example.com/v1"] {
            let e = CastingEndpoint(baseURL: url, model: "m")
            XCTAssertFalse(e.configured, url)
            XCTAssertNil(e.origin, url)
        }
        XCTAssertTrue(CastingEndpoint(baseURL: "http://127.0.0.1:11434/v1", model: "m").configured)
        XCTAssertNil(CastingEndpoint.origin(of: "ftp://llm.example.com/v1"))
    }

    /// 明文 HTTP 发往别的机器时设置里要提醒；本机回环和 https 不提醒。
    func testPlainTextWarningOnlyForRemoteHttp() {
        func plain(_ url: String) -> Bool { CastingEndpoint(baseURL: url, model: "m").sendsPlainText }
        XCTAssertTrue(plain("http://llm.example.com/v1"))
        XCTAssertFalse(plain("https://llm.example.com/v1"))
        XCTAssertFalse(plain("http://127.0.0.1:11434/v1"))
        XCTAssertFalse(plain(""))
    }

    func testFactoryRejectsUnconfiguredOpenAI() {
        let s = AppSettings(defaults: defaults)
        XCTAssertThrowsError(try CastingEngineFactory.make(s.castingEndpoint, secrets: MemoryCredentialStore())) { error in
            XCTAssertEqual(error as? CastingEngineFactory.Failure, .notConfigured)
        }
        s.openAIBaseURL = "https://llm.example.com/v1"
        s.openAIModel = "m"
        XCTAssertNoThrow(try CastingEngineFactory.make(s.castingEndpoint, secrets: MemoryCredentialStore()))
    }

    func testCloudOptionsNeedCredentialsAndRespectLocalOnly() throws {
        let s = AppSettings(defaults: defaults)
        let secrets = MemoryCredentialStore()
        s.volcEndpoint = "https://tts.example.com/api"
        XCTAssertNil(s.cloudRenderOptions(secrets: secrets).volc)
        XCTAssertFalse(s.cloudUsable(secrets: secrets))
        try secrets.setSecret("app", name: CredentialName.volcAppID)
        try secrets.setSecret("tok", name: CredentialName.volcToken)
        XCTAssertNil(s.cloudRenderOptions(secrets: secrets).volc, "没填每本书花费上限，云端不可用")
        s.cloudSpendLimitMicro = 20_000_000
        let opts = s.cloudRenderOptions(secrets: secrets)
        XCTAssertEqual(opts.volc?.appIdSecretName, CredentialName.volcAppID)
        XCTAssertEqual(opts.priceMicroYuanPer10kChars, s.volcPriceMicro)
        XCTAssertTrue(s.cloudUsable(secrets: secrets))
        s.localOnly = true
        XCTAssertTrue(s.cloudRenderOptions(secrets: secrets).localOnly)
        XCTAssertFalse(s.cloudUsable(secrets: secrets))
    }

    func testMemoryCredentialStoreTrimsAndDeletes() throws {
        let store = MemoryCredentialStore()
        try store.setSecret("  k  ", name: "x")
        XCTAssertEqual(store.getSecret(name: "x"), "k")
        try store.setSecret("   ", name: "x")
        XCTAssertNil(store.getSecret(name: "x"))
        try store.setSecret("k", name: "x")
        try store.deleteSecret(name: "x")
        XCTAssertNil(store.getSecret(name: "x"))
    }

    func testYuanFormatting() {
        XCTAssertEqual(Format.yuan(micro: 5_000_000), "5")
        XCTAssertEqual(Format.yuan(micro: 1_250_000), "1.25")
        XCTAssertEqual(Format.yuan(micro: 1_500_000), "1.5")
        XCTAssertEqual(Format.micro(yuan: "5"), 5_000_000)
        XCTAssertEqual(Format.micro(yuan: " 0.35 "), 350_000)
        XCTAssertNil(Format.micro(yuan: "-1"))
        XCTAssertNil(Format.micro(yuan: "abc"))
        XCTAssertNil(Format.micro(yuan: ""))
    }
}
