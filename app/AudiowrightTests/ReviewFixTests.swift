// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// 段 D 审查修复：费用确认不能被绕过（C-1）、选角时不能恢复渲染或试听（I-1）、
// 启动时的事件竞态（I-3）、试听遇到暂停（I-5）、发送确认按完整来源（M-6）。

import AWCore
import AWInferenceProtocol
import XCTest
@testable import Audiowright

/// 记录在飞请求数的假 TTS。
private final class CountingEngine: TtsEngine, @unchecked Sendable {
    private let lock = NSLock()
    private var active = 0
    private var peak = 0
    let delay: Duration

    init(delay: Duration) { self.delay = delay }

    var inFlight: Int { lock.withLock { active } }

    func synthesize(req: TtsRequest) async throws -> TtsAudio {
        lock.withLock { active += 1; peak = max(peak, active) }
        defer { lock.withLock { active -= 1 } }
        try await Task.sleep(for: delay)
        return TtsAudio(sampleRate: 24_000, modelId: "qwen3-tts-0.6b-customvoice-8bit", pcmF32le: Data(count: 1_200 * 4))
    }
}

/// 第一次被调用时记下 TTS 在飞数，然后交给脚本化的假 LLM。
private final class ProbeLlm: LlmEngine, @unchecked Sendable {
    private let inner: ScriptedCastingLlm
    private let probe: @Sendable () -> Int
    private let lock = NSLock()
    private var seen: Int?

    init(inner: ScriptedCastingLlm, probe: @escaping @Sendable () -> Int) {
        self.inner = inner
        self.probe = probe
    }

    var inFlightAtFirstCall: Int? { lock.withLock { seen } }

    func completeJson(request: LlmJsonRequest) async throws -> String {
        let now = probe()
        lock.withLock { if seen == nil { seen = now } }
        return try await inner.completeJson(request: request)
    }
}

@MainActor
final class ReviewFixTests: XCTestCase {
    private var tmp: TempDir!
    private var suiteName = ""
    private var model: AppModel?
    private var llm: any LlmEngine = ScriptedCastingLlm()
    private let secrets = MemoryCredentialStore()
    /// 保留的 .invalid 域名：万一放过了云端请求，也只会立刻失败，不会真的发出去。
    private static let endpoint = "https://tts.invalid/api/v1/tts"

    override func setUp() async throws {
        tmp = try TempDir("aw-review-fix")
        suiteName = "aw-review-\(UUID().uuidString)"
    }

    override func tearDown() async throws {
        await model?.closeProject()
        model = nil
        UserDefaults(suiteName: suiteName)?.removePersistentDomain(forName: suiteName)
        tmp = nil
    }

    private static var volcPlain: String { voiceCatalog().first { $0.engine == .volc && !$0.supportsEmotion }!.id }

    private func open(engine: any TtsEngine = FakeEngine(delay: .milliseconds(5)),
                      configure: (AppSettings) -> Void = { _ in }) async throws -> (AppModel, ProjectStore) {
        let settings = AppSettings(defaults: UserDefaults(suiteName: suiteName)!, persist: false)
        settings.memoryLimitMB = 4_000
        settings.maxLanes = 1
        configure(settings)
        let m = AppModel(settings: settings, recents: RecentProjectsStore(fileURL: tmp.url.appendingPathComponent("r.json")),
                         client: nil, configBox: ServiceConfigBox(settings.serviceConfig), credentials: secrets,
                         makeCastingEngine: { [unowned self] _ in llm }, makeEngine: { engine })
        model = m
        await m.open(url: try await tmp.createProject(CastingFlowTests.book))
        return (m, try XCTUnwrap(m.project, m.banner ?? "项目没有打开"))
    }

    /// 火山已配好（地址、凭据、每本书上限 100 元）。
    private func cloudReady(_ s: AppSettings) {
        try? secrets.setSecret("app", name: CredentialName.volcAppID)
        try? secrets.setSecret("tok", name: CredentialName.volcToken)
        s.volcEndpoint = Self.endpoint
        s.cloudSpendLimitMicro = 100_000_000
    }

    /// 第一句台词换成云端声音，返回它的 id。
    private func cloudLine(_ store: ProjectStore) async throws -> Int64 {
        let line = try XCTUnwrap(store.segments.first { $0.kind == .dialogue })
        await store.setVoiceOverride(line.id, Self.volcPlain)
        return line.id
    }

    /// 云端句被拦在“未确认的费用”前：渲染器报到达上限，这句没有被提交（没有失败、没有就绪）。
    private func assertGated(_ m: AppModel, _ store: ProjectStore, _ id: Int64, _ path: String) async throws {
        let renderer = try XCTUnwrap(m.renderer)
        try await waitUntil("\(path)：云端句停在费用确认前", timeout: 15) { renderer.spendLimitMessage != nil }
        await store.reloadSegment(id)
        let status = store.segment(id)?.status
        XCTAssertNotEqual(status, .failed, "\(path)：云端请求不该发出")
        XCTAssertNotEqual(status, .ready, "\(path)：云端句不该合成")
        XCTAssertNotEqual(status, .rendering, "\(path)：云端句不该开始合成")
        let spent = try await Task.detached { [p = store.project] in try p.cloudSpend().spentMicroYuan }.value
        XCTAssertEqual(spent, 0, path)
        // 从闸门验证通过后开始记录，排除费用确认前的本地声音请求。
        renderer.eventLog.setDebugEnabled(true)
    }

    // MARK: - C-1 费用确认

    func testCloudNeedsExplicitSpendLimit() throws {
        let s = AppSettings(defaults: UserDefaults(suiteName: suiteName)!, persist: false)
        try secrets.setSecret("app", name: CredentialName.volcAppID)
        try secrets.setSecret("tok", name: CredentialName.volcToken)
        s.volcEndpoint = Self.endpoint
        XCTAssertNil(s.cloudSpendLimitMicro, "默认不设上限")
        XCTAssertFalse(s.cloudUsable(secrets: secrets), "没设上限不能用云端")
        s.cloudSpendLimitMicro = 20_000_000
        XCTAssertTrue(s.cloudUsable(secrets: secrets))
    }

    func testGenerateWhileLocalOnlyThenEnablingCloudStillAsksBeforeSpending() async throws {
        let (m, store) = try await open { s in
            self.cloudReady(s)
            s.localOnly = true
        }
        let id = try await cloudLine(store)
        await m.generateBook()
        XCTAssertNil(m.costConfirm, "只用本机时不会花钱，不弹确认")
        m.settings.localOnly = false
        await m.applyCloudSettings()
        try await assertGated(m, store, id, "关掉只用本机")
    }

    func testAddingCredentialsLaterStillAsksBeforeSpending() async throws {
        let (m, store) = try await open { $0.cloudSpendLimitMicro = 100_000_000 }
        let id = try await cloudLine(store)
        await m.generateBook()
        try await waitUntil("先被拦") { m.renderer?.cloudBlock != nil }
        cloudReady(m.settings)
        await m.applyCloudSettings()
        try await assertGated(m, store, id, "补配凭据")
    }

    func testResumeAfterGateDoesNotSpend() async throws {
        let (m, store) = try await open { self.cloudReady($0) }
        let id = try await cloudLine(store)
        await m.renderer?.enqueueBook()
        try await assertGated(m, store, id, "排队")
        m.renderer?.resume()
        try await Task.sleep(for: .milliseconds(600))
        try await assertGated(m, store, id, "继续渲染")
    }

    func testExportRangeIsGated() async throws {
        let (m, store) = try await open { self.cloudReady($0) }
        let id = try await cloudLine(store)
        m.showExport()
        await m.renderExportRange()
        XCTAssertNotNil(m.costConfirm)
        m.closeExport()
        XCTAssertNil(m.exporter)
        XCTAssertEqual(m.costConfirmAction, .exportRange(nil))
        // 显式触发当前章后台渲染，不依赖改声音时打开项目的预热任务是否仍在运行。
        m.afterEdit()
        try await assertGated(m, store, id, "导出范围")
    }

    func testPreviewIsGated() async throws {
        let (m, store) = try await open { self.cloudReady($0) }
        let id = try await cloudLine(store)
        let renderer = try XCTUnwrap(m.renderer)
        await m.preview.start(store: store, renderer: renderer)
        try await assertGated(m, store, id, "按章试听")
        m.preview.stop()
    }

    func testFocusAfterVoiceChangeIsGated() async throws {
        let (m, store) = try await open { self.cloudReady($0) }
        let id = try await cloudLine(store)
        m.afterEdit()
        try await assertGated(m, store, id, "改声音后当前章自动合成")
    }

    func testConfirmingCostAllowsExactlyTheEstimate() async throws {
        let (m, store) = try await open { self.cloudReady($0) }
        _ = try await cloudLine(store)
        await m.generateBook()
        let estimate = try XCTUnwrap(m.costConfirm)
        await m.confirmCost()
        let spend = try await Task.detached { [p = store.project] in try p.cloudSpend() }.value
        XCTAssertEqual(spend.limitMicroYuan, spend.spentMicroYuan + estimate.costMicroYuan, "确认的额度就是本书上限")
    }

    // MARK: - 复审 N-I1：先撞上闸门，再从别的入口确认费用

    /// 连接失败后的退避会把状态立即还原为待合成，直接验证指定句的开始事件。
    private func waitStarted(_ store: ProjectStore, _ id: Int64, _ path: String) async throws {
        let renderer = try XCTUnwrap(model?.renderer)
        let chapter = try XCTUnwrap(store.segment(id)?.chapterId)
        defer { renderer.eventLog.clear() }
        try await waitUntil("\(path)：费用确认后未提交指定云端句", timeout: 15) {
            renderer.eventLog.debugLines.contains { $0.hasSuffix("segment_started id=\(id) chapter=\(chapter)") }
        }
    }

    func testConfirmingGenerateAfterGateResumesRendering() async throws {
        let (m, store) = try await open { self.cloudReady($0) }
        let id = try await cloudLine(store)
        m.afterEdit()
        try await assertGated(m, store, id, "打开书先撞上闸门")
        await m.generateBook()
        XCTAssertNotNil(m.costConfirm)
        await m.confirmCost()
        let renderer = try XCTUnwrap(m.renderer)
        XCTAssertNil(renderer.spendLimitMessage, "确认后不能还说费用没确认")
        XCTAssertNotEqual(renderer.state, .paused)
        try await waitStarted(store, id, "生成有声书")
    }

    func testConfirmingExportRangeAfterGateResumesRendering() async throws {
        let (m, store) = try await open { self.cloudReady($0) }
        let id = try await cloudLine(store)
        m.afterEdit()
        try await assertGated(m, store, id, "打开书先撞上闸门")
        m.showExport()
        await m.renderExportRange()
        XCTAssertNotNil(m.costConfirm)
        m.closeExport()
        XCTAssertNil(m.exporter)
        await m.confirmCost()
        XCTAssertNil(m.renderer?.spendLimitMessage)
        try await waitStarted(store, id, "导出范围")
    }

    /// 复审 N-M3：选角保持期间确认费用，选角结束后要接着合成。
    func testConfirmingCostWhileCastingResumesAfterCasting() async throws {
        let (m, store) = try await open { self.cloudReady($0) }
        let id = try await cloudLine(store)
        m.afterEdit()
        try await assertGated(m, store, id, "先撞上闸门")
        llm = ScriptedCastingLlm(holdAfter: 0)
        await m.beginCasting()
        await m.reviewCostToResume()
        await m.confirmCost()
        await m.casting?.cancel()
        try await waitStarted(store, id, "选角结束后")
    }

    // MARK: - 复审 N-I2：等清空时关书

    func testClosingBookWhileCastingWaitsNeverStartsLlm() async throws {
        let tts = CountingEngine(delay: .milliseconds(1_500))
        let probe = ProbeLlm(inner: ScriptedCastingLlm()) { tts.inFlight }
        llm = probe
        let (m, _) = try await open(engine: tts)
        try await waitUntil("有句子在合成") { tts.inFlight > 0 }
        let casting = try XCTUnwrap(m.casting)
        let starting = Task { await m.beginCasting() }
        try await waitUntil("显示运行中") { casting.phase == .running }
        await m.closeProject()
        await starting.value
        try await Task.sleep(for: .milliseconds(600))
        XCTAssertNil(probe.inFlightAtFirstCall, "书关了，选角不能再启动")
        XCTAssertNotEqual(casting.phase, .running)
    }

    // MARK: - I-1 选角期间暂停合成

    func testResumeIsRejectedWhileCasting() async throws {
        llm = ScriptedCastingLlm(holdAfter: 0)
        let (m, _) = try await open()
        await m.beginCasting()
        XCTAssertEqual(m.casting?.phase, .running)
        m.renderer?.resume()
        XCTAssertEqual(m.renderer?.state, .paused, "选角中不能继续渲染")
    }

    func testVoicePreviewIsBlockedWhileCasting() async throws {
        llm = ScriptedCastingLlm(holdAfter: 0)
        let (m, store) = try await open()
        await m.beginCasting()
        m.voicePreview.toggle(voiceID: VoiceCatalog.defaultID, language: store.summary.language)
        XCTAssertNil(m.voicePreview.loadingID, "选角中不能试听")
        XCTAssertNotNil(m.voicePreview.errorText)
        await m.preview.start(store: store, renderer: try XCTUnwrap(m.renderer))
        XCTAssertFalse(m.preview.isActive, "选角中不能按章试听")
    }

    func testCastingWaitsForInFlightSpeechToDrain() async throws {
        let tts = CountingEngine(delay: .milliseconds(800))
        let probe = ProbeLlm(inner: ScriptedCastingLlm()) { tts.inFlight }
        llm = probe
        let (m, _) = try await open(engine: tts)
        try await waitUntil("有句子在合成") { tts.inFlight > 0 }
        await m.beginCasting()
        try await waitUntil("选角开始调用 LLM") { probe.inFlightAtFirstCall != nil }
        XCTAssertEqual(probe.inFlightAtFirstCall, 0, "LLM 开始前 TTS 在飞请求要清零")
    }

    /// M-4：选角已显示“运行中”、任务还没建好（在等渲染器清空）时点暂停，不能丢。
    func testPauseWhileCastingIsStartingIsKept() async throws {
        let tts = CountingEngine(delay: .milliseconds(800))
        llm = ScriptedCastingLlm(delay: .milliseconds(200))
        let (m, _) = try await open(engine: tts)
        try await waitUntil("有句子在合成") { tts.inFlight > 0 }
        let casting = try XCTUnwrap(m.casting)
        let starting = Task { await m.beginCasting() }
        try await waitUntil("显示运行中") { casting.phase == .running }
        casting.pause()
        await starting.value
        try await waitUntil("补上暂停", timeout: 15) { casting.phase != .running }
        if case .paused = casting.phase {} else { XCTFail("应当停在已暂停，实际是 \(casting.phase)") }
    }

    // MARK: - I-3 启动时的事件竞态

    func testBlockedEventDuringLaunchKeepsPausedState() async throws {
        let (m, store) = try await open { $0.cloudSpendLimitMicro = 100_000_000 }
        _ = try await cloudLine(store)
        await m.renderer?.enqueueBook()
        try await waitUntil("第一次被拦") { m.renderer?.cloudBlock != nil }
        let renderer = try XCTUnwrap(m.renderer)
        // 重启时让事件先于“启动完成”到达主线程
        renderer.afterRendererStarted = { try? await Task.sleep(for: .milliseconds(500)) }
        await renderer.restart()
        try await waitUntil("重启后再被拦") { renderer.cloudBlock != nil }
        XCTAssertEqual(renderer.state, .paused, "横幅说已暂停，状态也必须是已暂停")
    }

    /// 复审 N-M1：事件比“渲染器赋值”还早到主线程。
    func testBlockedEventBeforeRendererAssignedKeepsPausedState() async throws {
        let (m, store) = try await open { $0.cloudSpendLimitMicro = 100_000_000 }
        _ = try await cloudLine(store)
        await m.renderer?.enqueueBook()
        try await waitUntil("第一次被拦") { m.renderer?.cloudBlock != nil }
        let renderer = try XCTUnwrap(m.renderer)
        renderer.beforeRendererAssigned = { try? await Task.sleep(for: .milliseconds(500)) }
        await renderer.restart()
        try await waitUntil("重启后再被拦") { renderer.cloudBlock != nil }
        XCTAssertEqual(renderer.state, .paused, "横幅说已暂停，状态也必须是已暂停")
    }

    /// 渲染器启动途中打开切换确认框：扣住的句子要补发给新渲染器。
    func testHoldDuringLaunchReachesTheNewRenderer() async throws {
        let (m, store) = try await open { $0.cloudSpendLimitMicro = 100_000_000 }
        let renderer = try XCTUnwrap(m.renderer)
        renderer.pause()
        let line = try await cloudLine(store)
        renderer.beforeRendererAssigned = { renderer.holdCloud([line]) }
        await renderer.restart()
        renderer.beforeRendererAssigned = nil
        renderer.resume()
        try await waitUntil("本机句做完") {
            store.segments.allSatisfy { $0.id == line || $0.kind == .pause || $0.status == .ready }
        }
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertNil(renderer.cloudBlock, "扣住的句子还是被派发了")
        renderer.holdCloud([])
        try await waitUntil("放开后才轮到它") { renderer.cloudBlock != nil }
    }

    // MARK: - I-5 试听遇到暂停

    func testPreviewRefusesWhenRendererPaused() async throws {
        let (m, store) = try await open()
        let renderer = try XCTUnwrap(m.renderer)
        renderer.pause()
        await m.preview.start(store: store, renderer: renderer)
        XCTAssertFalse(m.preview.isActive)
        XCTAssertNotNil(m.preview.error)
    }

    func testPreviewStopsWhenRendererPausesMidway() async throws {
        let (m, store) = try await open(engine: FakeEngine(delay: .milliseconds(300)))
        let renderer = try XCTUnwrap(m.renderer)
        m.preview.waitTimeout = .seconds(60)
        await m.preview.start(store: store, renderer: renderer)
        renderer.pause()
        try await waitUntil("试听随之停下", timeout: 5) { !m.preview.isActive }
        XCTAssertNotNil(m.preview.error)
    }

    // MARK: - M-2 诊断包的推理服务数字

    func testDiagnosticsIncludeInferenceNumbers() {
        let status = ServiceStatus(configured: true, modelID: .qwen3CustomVoice0_6B, lanes: 2,
                                   degradedReason: "/private/path 不该出现", queued: 3,
                                   workers: [WorkerStatus(pid: 1, modelID: .qwen3CustomVoice0_6B, state: .busy, peakMemoryMB: 900)])
        let text = Diagnostics.inference(status)
        XCTAssertTrue(text.contains("lanes=2"))
        XCTAssertTrue(text.contains("tts_queued=3"))
        XCTAssertTrue(text.contains("tts_worker_1=model=qwen3-tts-0.6b-customvoice-8bit state=busy peak_mb=900"))
        XCTAssertFalse(text.contains("llm"), "推理服务里已经没有本机 LLM")
        XCTAssertTrue(text.contains("tts_degraded=true"))
        XCTAssertFalse(text.contains("/private"), "降级原因可能带路径，不写进诊断包")
    }

    /// 复审 N-M5：设置页回填保留到微元，离开时自动保存不会改掉金额。
    func testExactYuanRoundTrips() {
        for micro: UInt64 in [0, 5_000, 1_000_000, 20_000_000, 5_123_456, 100] {
            XCTAssertEqual(Format.micro(yuan: Format.yuanExact(micro: micro)), micro)
        }
        XCTAssertEqual(Format.yuanExact(micro: 5_000), "0.005")
        XCTAssertEqual(Format.yuanExact(micro: 20_000_000), "20")
    }

    // MARK: - M-6 发送确认按完整来源

    func testConsentAskedAgainWhenSchemeOrPortChanges() async throws {
        let (m, store) = try await open { s in
            s.openAIBaseURL = "https://llm.example.com/v1"
            s.openAIModel = "m"
        }
        await m.beginCasting()
        await m.confirmCastingConsent()
        try await waitUntil("跑完") { m.casting?.phase == .review }
        await m.casting?.cancel()
        _ = store
        m.settings.openAIBaseURL = "http://llm.example.com/v1"
        await m.beginCasting()
        XCTAssertEqual(m.castingConsentHost, "llm.example.com", "换成明文 http 要再问")
        m.castingConsentHost = nil
        m.settings.openAIBaseURL = "https://llm.example.com:8443/v1"
        await m.beginCasting()
        XCTAssertNotNil(m.castingConsentHost, "换端口要再问")
    }
}
