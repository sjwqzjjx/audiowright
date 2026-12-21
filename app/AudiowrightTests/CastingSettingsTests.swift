// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import AWInference
import AWInferenceProtocol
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

    private func settings(memoryMB: Int) -> AppSettings {
        let s = AppSettings(defaults: defaults)
        s.memoryLimitMB = memoryMB
        return s
    }

    func testNewSettingsDefaultsAndPersist() {
        let s = AppSettings(defaults: defaults)
        XCTAssertNil(s.castingEngine)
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

    func testSmallTierWithoutOpenAIFallsBackToLocalDraft() {
        let s = settings(memoryMB: MemoryBudget.llm4BThresholdMB - 1)
        let r = s.castingResolution
        XCTAssertEqual(r.choice, .local)
        XCTAssertEqual(r.localModel, .qwen3_1_7B)
        XCTAssertTrue(r.draftQuality)
        XCTAssertTrue(r.recommended)
        XCTAssertNil(r.host)
    }

    func testSmallTierRecommendsOpenAIWhenConfigured() {
        let s = settings(memoryMB: MemoryBudget.llm4BThresholdMB - 1)
        s.openAIBaseURL = " https://LLM.Example.com/v1 "
        s.openAIModel = "some-model"
        let r = s.castingResolution
        XCTAssertEqual(r.choice, .openAI)
        XCTAssertEqual(r.host, "llm.example.com")
        XCTAssertFalse(r.draftQuality)
    }

    func testLargeTierDefaultsToLocal4B() {
        let s = settings(memoryMB: MemoryBudget.llm4BThresholdMB + 1000)
        s.openAIBaseURL = "https://llm.example.com/v1"
        s.openAIModel = "m"
        let r = s.castingResolution
        XCTAssertEqual(r.choice, .local)
        XCTAssertEqual(r.localModel, .qwen3_4B)
        XCTAssertFalse(r.draftQuality)
    }

    func testExplicitChoiceWins() {
        let s = settings(memoryMB: MemoryBudget.llm4BThresholdMB - 1)
        s.openAIBaseURL = "https://llm.example.com/v1"
        s.openAIModel = "m"
        s.castingEngine = CastingEngineChoice.local.rawValue
        XCTAssertEqual(s.castingResolution.choice, .local)
        XCTAssertFalse(s.castingResolution.recommended)
    }

    func testHostExtraction() {
        XCTAssertEqual(CastingEngineResolution.host(of: "http://a.b.c:8080/v1"), "a.b.c")
        XCTAssertNil(CastingEngineResolution.host(of: "not a url"))
        XCTAssertNil(CastingEngineResolution.host(of: ""))
    }

    func testFactoryRejectsUnconfiguredOpenAI() {
        let s = settings(memoryMB: 4000)
        s.castingEngine = CastingEngineChoice.openAI.rawValue
        XCTAssertThrowsError(try CastingEngineFactory.make(s.castingResolution, client: nil,
                                                            secrets: MemoryCredentialStore()))
        s.openAIBaseURL = "https://llm.example.com/v1"
        s.openAIModel = "m"
        XCTAssertNoThrow(try CastingEngineFactory.make(s.castingResolution, client: nil,
                                                        secrets: MemoryCredentialStore()))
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
