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
            await model.beginCasting()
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
        for host in ["localhost", "localhost.", "127.0.0.1", "127.0.0.2", "[::1]", "[::ffff:127.0.0.1]", "api.localhost"] {
            XCTAssertTrue(CastingEndpoint(baseURL: "http://\(host):8080/v1", model: "m").isLocalService, host)
        }
        XCTAssertTrue(CastingEndpoint(baseURL: "", model: "").isLocalService, "未配置按本机")
        XCTAssertEqual(CastingEndpoint.origin(of: "http://[::1]/v1"), "http://[::1]:80")
        XCTAssertNil(CastingEndpoint.origin(of: "https://example.org@wrong.example.org/v1"))
    }

    /// `.local` 是局域网 mDNS 主机，常常是另一台机器；只有本机自己的名字才算本机。
    func testMdnsAndSingleLabelHostsAreRemoteUnlessItIsThisMac() {
        let own: Set<String> = ["this-mac.local", "this-mac"]
        func local(_ host: String) -> Bool {
            CastingEndpoint(baseURL: "http://\(host):8080/v1", model: "m").isLocalService(machineNames: own)
        }
        for host in ["other-mac.local", "studio", "other-mac.local.", "192.168.1.20", "[fe80::1]", "llm.example.org"] {
            XCTAssertFalse(local(host), host)
        }
        for host in ["this-mac.local", "THIS-MAC.local", "this-mac", "this-mac.local.", "localhost", "127.0.0.1", "[::1]"] {
            XCTAssertTrue(local(host), host)
        }
        // 本机名只给出带 .local 的形式时，去掉后缀的单段名也算本机，反之亦然。
        XCTAssertTrue(CastingEndpoint(baseURL: "http://this-mac:1/v1", model: "m")
            .isLocalService(machineNames: ["this-mac.local"]))
        XCTAssertTrue(CastingEndpoint(baseURL: "http://this-mac.local:1/v1", model: "m")
            .isLocalService(machineNames: ["this-mac"]))
        XCTAssertFalse(CastingEndpoint(baseURL: "http://mac.local:1/v1", model: "m").isLocalService(machineNames: []))
    }

    /// 主线程只读缓存：没在后台取到完整本机名之前，用不查 DNS 的 gethostname 结果判断。
    func testMachineNamesUseCacheAndQuickFallback() async {
        LocalMachineNames.resetForTesting()
        let quick = LocalMachineNames.quick
        XCTAssertFalse(quick.isEmpty, "gethostname 至少给出一个名字")
        XCTAssertEqual(LocalMachineNames.current, quick, "后台还没取到时只用不查 DNS 的名字")
        await LocalMachineNames.prefetch().value
        XCTAssertTrue(LocalMachineNames.current.isSuperset(of: quick))
        // 本机名判定本机（用当前缓存，不在主线程查 DNS）
        let own = try? XCTUnwrap(quick.first)
        if let own {
            XCTAssertTrue(CastingEndpoint(baseURL: "http://\(own):8080/v1", model: "m").isLocalService)
        }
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

    func testOneTimeChapterResumeDoesNotAuthorizeBook() async throws {
        _ = try await open()
        let casting = try XCTUnwrap(model.casting)
        casting.chapterOnly = true
        await model.beginCasting()
        await model.confirmCastingConsent()
        try await waitUntil("单章已开始") { self.llm.callCount > 0 }
        casting.pause()
        try await waitUntil("单章已暂停") { !casting.isRunning }
        let before = llm.callCount
        casting.chapterOnly = false
        await model.resumeCasting()
        XCTAssertEqual(model.castingConsent?.onceTitle, "仅确认本次")
        XCTAssertEqual(llm.callCount, before)
        await model.confirmCastingConsent()
        try await waitUntil("单章续跑") { self.llm.callCount > before }
        XCTAssertNil(casting.store.castingConsentHost)
        await casting.cancel()
        try await waitUntil("取消单章任务") { casting.phase == .idle }
        await model.beginCasting()
        XCTAssertEqual(model.castingConsent?.scope, .book)
        model.declineCastingConsent()
    }

    /// 续跑时可明确选择整书沿用。
    func testResumeConsentIsRemembered() async throws {
        _ = try await open()
        await model.beginCasting()
        await model.confirmCastingConsent()
        let casting = try XCTUnwrap(model.casting)
        try await waitUntil("假引擎收到请求") { self.llm.callCount > 0 }
        casting.pause()
        try await waitUntil("选角已暂停") { !casting.isRunning }
        // 清掉本书记录，模拟只确认过续跑
        let store = try XCTUnwrap(model.project)
        await store.writeConsentHost(nil)
        await model.resumeCasting()
        XCTAssertNotNil(model.castingConsent)
        await model.confirmCastingConsent(rememberForBook: true)
        XCTAssertEqual(store.castingConsentHost, "https://llm.example.org:443")
        try await waitUntil("续跑已开始") { casting.isRunning }
        casting.pause()
        try await waitUntil("又暂停了") { !casting.isRunning }
        await model.resumeCasting()
        XCTAssertNil(model.castingConsent, "同一来源和模型续跑不再确认")
    }

    /// 续跑换了模型：任务的引擎标签记成“原模型 ＋ 新模型”，面板能看出草稿来自不止一个模型。
    func testResumeWithAnotherModelRecordsBothLabels() async throws {
        _ = try await open()
        await model.beginCasting()
        await model.confirmCastingConsent()
        let casting = try XCTUnwrap(model.casting)
        try await waitUntil("假引擎收到请求") { self.llm.callCount > 0 }
        casting.pause()
        try await waitUntil("选角已暂停") { !casting.isRunning }
        XCTAssertFalse(casting.mixesModels)
        model.settings.openAIModel = "second"
        await model.resumeCasting()
        await model.confirmCastingConsent()
        try await waitUntil("续跑已开始") { casting.isRunning && casting.engineLabel.contains("＋") }
        let project = try XCTUnwrap(model.project).project
        let job = try await Task.detached { try project.castingJob() }.value
        XCTAssertEqual(casting.engineLabel, job?.engineLabel)
        XCTAssertTrue(casting.engineLabel.contains("second"))
        XCTAssertTrue(casting.mixesModels)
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

    /// 远程选角期间：播放、试听、预热用同一个判定；不稳定的台词给出原因，播放器据此停下提示。
    func testPlaybackReasonMatchesWarmupFilterDuringRemoteCasting() async throws {
        _ = try await open(importing: true)
        let renderer = try XCTUnwrap(model.renderer)
        let store = renderer.store
        let line = try XCTUnwrap(store.segments.first { $0.kind == .dialogue })
        let narration = try XCTUnwrap(store.segments.first { $0.kind == .narration })
        XCTAssertNotNil(renderer.playbackBlockedReason(narration.id), "选角开始前什么都不合成")
        await model.confirmCastingConsent()
        XCTAssertEqual(renderer.playbackBlockedReason(line.id), "这句台词要等选角确认后再合成")
        XCTAssertNil(renderer.playbackBlockedReason(narration.id))
        // 别的章（没加载）的句子也要按同一判定处理
        let other = try XCTUnwrap(store.chapters.first { $0.id != store.selectedChapterID && $0.narrate })
        let project = store.project
        let otherIDs = try await Task.detached { try project.segments(chapterId: other.id, offset: 0, limit: 1000).map(\.id) }.value
        let ids = [line.id, narration.id] + otherIDs
        let allowed = await renderer.warmupAllowed(ids)
        await renderer.preparePlaybackChecks(ids)
        XCTAssertEqual(allowed, ids.filter { renderer.playbackBlockedReason($0) == nil })
        XCTAssertFalse(allowed.contains(line.id))
        XCTAssertTrue(allowed.contains(narration.id))
    }

    /// 远程选角期间的按章试听：不会合成的句子直接跳过并计数，不在它上面干等。
    func testPreviewSkipsLinesThatWaitForCasting() async throws {
        _ = try await open(importing: true)
        let renderer = try XCTUnwrap(model.renderer)
        await model.confirmCastingConsent()
        try await waitUntil("远程选角放开本机预热") { PreviewPlayer.blockedReason(renderer) == nil }
        var played = 0
        let preview = PreviewPlayer { _ in played += 1 }
        preview.waitTimeout = .seconds(15)
        await preview.start(store: renderer.store, renderer: renderer)
        let ids = preview.plan.flatMap(\.segmentIds)
        await renderer.preparePlaybackChecks(ids)
        let blocked = ids.filter { renderer.playbackBlockedReason($0) != nil }
        try await waitUntil("试听结束", timeout: 30) { !preview.isActive }
        XCTAssertEqual(preview.castingSkipped, blocked.count)
        XCTAssertEqual(played, ids.count - blocked.count)
        XCTAssertEqual(preview.castingSkipNotice == nil, blocked.isEmpty)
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
