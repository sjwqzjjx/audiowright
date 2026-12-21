// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import XCTest
@testable import Audiowright

@MainActor
final class M25CastingPolicyTests: XCTestCase {
    private let suite = "aw-m25-policy-\(UUID().uuidString)"
    private var tmp: TempDir!
    private var model: AppModel!
    private let llm = ScriptedCastingLlm(holdAfter: 0)

    override func setUp() async throws {
        tmp = try TempDir("aw-m25-policy")
    }

    override func tearDown() async throws {
        await model?.closeProject()
        model = nil
        UserDefaults(suiteName: suite)?.removePersistentDomain(forName: suite)
        tmp = nil
    }

    private func open(importing: Bool = false, delay: Duration = .milliseconds(10),
                      casting: ScriptedCastingLlm? = nil) async throws -> FakeEngine {
        let settings = AppSettings(defaults: UserDefaults(suiteName: suite)!, persist: false)
        settings.openAIBaseURL = "https://llm.example.org/v1"
        settings.openAIModel = "first"
        settings.maxLanes = 1
        let engine = FakeEngine(delay: delay)
        let fake = casting ?? llm
        model = AppModel(settings: settings, recents: RecentProjectsStore(fileURL: tmp.url.appendingPathComponent("r.json")),
                         client: nil, configBox: ServiceConfigBox(settings.serviceConfig),
                         makeCastingEngine: { _ in fake }, makeEngine: { engine })
        let url = try await tmp.createProject(TestBooks.small)
        if importing {
            let project = try Project.open(path: url.path)
            _ = try project.setNarrationMode(mode: .multi)
            await model.finishImport(try project.summary(), narration: .multi)
        } else {
            await model.open(url: url)
        }
        return engine
    }

    func testEffortAndLocalEndpoints() async throws {
        _ = try await open()
        let settings = model.settings
        XCTAssertTrue(settings.castingEndpoint.lowEffort)
        settings.defaults.set(false, forKey: AppSettings.castingLowEffortKey)
        XCTAssertFalse(settings.castingEndpoint.lowEffort)
        XCTAssertFalse(settings.castingEndpoint.isLocalService)
        for host in ["localhost", "localhost.", "127.0.0.1", "127.0.0.2", "[::1]", "[::ffff:127.0.0.1]", "mac.local"] {
            XCTAssertTrue(CastingEndpoint(baseURL: "http://\(host):8080/v1", model: "m").isLocalService, host)
        }
        XCTAssertEqual(CastingEndpoint.origin(of: "http://[::1]/v1"), "http://[::1]:80")
        XCTAssertNil(CastingEndpoint.origin(of: "https://example.org@wrong.example.org/v1"))
    }

    func testConfirmationCannotMoveToAnotherModelOrWindow() async throws {
        _ = try await open()
        let store = try XCTUnwrap(model.project)
        await model.beginCasting()
        model.settings.openAIModel = "second"
        await model.confirmCastingConsent()
        XCTAssertNil(store.castingConsentHost)
        XCTAssertEqual(llm.callCount, 0)
        await model.beginCasting()
        let old = try XCTUnwrap(model.castingConsent)
        XCTAssertEqual(old.endpoint.model, "second")
        await model.open(url: store.url)
        await model.beginCasting()
        let fresh = try XCTUnwrap(model.castingConsent)
        await model.confirmCastingConsent(id: old.id)
        XCTAssertEqual(model.castingConsent?.id, fresh.id)
        XCTAssertEqual(llm.callCount, 0)
    }

    func testStoredConsentRequiresSamePathAndModelOnResume() async throws {
        _ = try await open()
        await model.beginCasting()
        await model.confirmCastingConsent()
        let casting = try XCTUnwrap(model.casting)
        try await waitUntil("假引擎收到请求") { self.llm.callCount > 0 }
        casting.pause()
        try await waitUntil("选角已暂停") { !casting.isRunning }
        let before = llm.callCount
        model.settings.openAIModel = "second"
        await model.resumeCasting()
        XCTAssertEqual(model.castingConsent?.endpoint.model, "second")
        model.declineCastingConsent()
        model.settings.openAIModel = "first"
        model.settings.openAIBaseURL = "https://llm.example.org/v2"
        await model.resumeCasting()
        XCTAssertNotNil(model.castingConsent)
        XCTAssertEqual(llm.callCount, before)
        model.declineCastingConsent()
        model.settings.openAIBaseURL = "https://llm.example.org/v1"
        await model.resumeCasting()
        XCTAssertNil(model.castingConsent)
        XCTAssertTrue(casting.isRunning)
    }

    func testRemoteDoesNotDrainLocalSpeech() async throws {
        let engine = try await open(delay: .seconds(4))
        let renderer = try XCTUnwrap(model.renderer)
        try await waitUntil("本机合成已开始") { engine.callCount > 0 }
        await model.beginCasting()
        await model.confirmCastingConsent()
        try await waitUntil("选角与本机合成并行") { self.llm.callCount > 0 }
        XCTAssertGreaterThan(try renderer.store.project.bookRenderStatus().rendering, 0)
        XCTAssertFalse(renderer.isHeldForCasting)
        XCTAssertNil(PreviewPlayer.blockedReason(renderer))
        XCTAssertNil(model.voicePreview.blockedReason?())
    }

    func testImportRefreshesChangedConsentWithoutStartingEitherEngine() async throws {
        let engine = try await open(importing: true)
        let old = try XCTUnwrap(model.castingConsent)
        model.settings.openAIBaseURL = "http://other.example.org:9000/v2"
        await model.confirmCastingConsent(id: old.id)
        let updated = try XCTUnwrap(model.castingConsent)
        XCTAssertNotEqual(updated.id, old.id)
        XCTAssertEqual(updated.endpoint.origin, "http://other.example.org:9000")
        XCTAssertNil(model.project?.castingConsentHost)
        XCTAssertEqual(llm.callCount, 0)
        XCTAssertEqual(engine.callCount, 0)
        XCTAssertEqual(model.renderer?.state, .paused)
    }

    func testCloudSettingsCannotEnablePaidWorkDuringReviewAndApplyKeepsPause() async throws {
        _ = try await open(importing: true, casting: ScriptedCastingLlm())
        let renderer = try XCTUnwrap(model.renderer)
        await model.confirmCastingConsent()
        try await waitUntil("等待审核") { self.model.casting?.phase == .review }
        let settings = model.settings
        settings.volcEndpoint = "https://unused.invalid/tts"
        let cloud = CloudRenderOptions(volc: settings.volcConfig(), localOnly: false,
                                       priceMicroYuanPer10kChars: settings.volcPriceMicro)
        await renderer.apply(cloud: cloud)
        XCTAssertNil(renderer.cloud?.volc)
        XCTAssertEqual(try renderer.store.project.cloudSpend().spentMicroYuan, 0)
        renderer.pause()
        await model.applyCasting()
        XCTAssertFalse(model.awaitingCastingApply)
        XCTAssertEqual(renderer.cloud, cloud)
        XCTAssertEqual(renderer.state, .paused)
        XCTAssertEqual(try renderer.store.project.cloudSpend().spentMicroYuan, 0)
    }

    func testImportWarmsOnlyStableVoicesAndKeepsManualPause() async throws {
        let engine = try await open(importing: true)
        let renderer = try XCTUnwrap(model.renderer)
        let store = renderer.store
        XCTAssertEqual(engine.callCount, 0)
        let line = try XCTUnwrap(store.segments.first { $0.kind == .dialogue })
        var narration = try XCTUnwrap(store.segments.first { $0.kind == .narration })
        XCTAssertTrue(renderer.stableLocalSegment(narration))
        narration.voiceOverride = "volc:example"
        XCTAssertFalse(renderer.stableLocalSegment(narration))
        XCTAssertFalse(renderer.stableLocalSegment(line))
        await model.confirmCastingConsent()
        renderer.hintPlayback(line.id)
        renderer.enqueuePreview([line.id])
        await renderer.enqueueBook()
        try await waitUntil("本机旁白预热完成") { engine.callCount > 0 && renderer.state == .idle }
        XCTAssertFalse(engine.requests.contains { $0.text == line.textSpoken })
        XCTAssertEqual(try store.project.segment(id: line.id).status, .pending)
        XCTAssertTrue(try store.project.queue().isEmpty)
        renderer.pause()
        await model.casting?.cancel()
        try await waitUntil("放弃审核") { !self.model.awaitingCastingApply }
        await renderer.restart()
        XCTAssertEqual(renderer.state, .paused)
        renderer.resume()
        try await waitUntil("手动继续后合成台词") { engine.requests.contains { $0.text == line.textSpoken } }
    }

    func testLoopbackHoldsRendererWithoutOverridingManualPause() async throws {
        _ = try await open()
        let renderer = try XCTUnwrap(model.renderer)
        renderer.pause()
        model.settings.openAIBaseURL = "http://127.0.0.1:11434/v1"
        await model.beginCasting()
        await model.confirmCastingConsent()
        XCTAssertTrue(renderer.isHeldForCasting)
        XCTAssertNotNil(model.voicePreview.blockedReason?())
        await model.casting?.cancel()
        try await waitUntil("本机选角释放") { !renderer.isHeldForCasting }
        XCTAssertEqual(renderer.state, .paused)
    }
}
