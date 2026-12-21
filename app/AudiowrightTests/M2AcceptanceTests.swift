// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// M2 验收（端到端，只在 AW_ACCEPTANCE=1 且有 AW_MODELS_DIR 时跑，用 scripts/m2-acceptance.sh）：
// - 本机 4B / 1.7B 跑选角评测集（与 `cargo run -p aw-casting --example eval` 同样例、同口径）；
// - 中文《西游记》前 2 回、英文《Pride and Prejudice》前 3 章：导入 → 多人演播 → 自动选角（OpenAI 兼容，
//   开发端点由 AW_TEST_LLM_* 给出）→ 审核全部接受 → 自动分配声音 → 全部渲染（本机 Qwen3-TTS）→ 导出 M4B，
//   另导出一份 48 kHz 立体声播客预设；
// - 8 GB 档位：推理内存上限 4096 MB，本机 1.7B 选角 + 0.6B 渲染跑英文第 1 章，50 ms 采样内存与工作进程。

import AWCore
import AWInferenceProtocol
import XCTest
@testable import Audiowright

@MainActor
final class M2AcceptanceTests: XCTestCase {
    private var model: AppModel?
    private var suiteName = ""

    override func setUp() async throws {
        suiteName = "org.audiowright.m2-acceptance-\(UUID().uuidString)"
    }

    override func tearDown() async throws {
        await model?.closeProject()
        model = nil
        UserDefaults(suiteName: suiteName)?.removePersistentDomain(forName: suiteName)
        if LiveService.modelsDirectory != nil {
            await LiveService.killLeftovers()
            await LiveService.killLlmLeftovers()
        }
    }

    // MARK: - 前置条件

    /// 要求跑验收却缺模型、缺端点：算失败，不能 XCTSkip（脚本会把跳过当成假通过）。
    private func requireAcceptance() throws -> String {
        guard ProcessInfo.processInfo.environment["AW_ACCEPTANCE"] == "1" else {
            throw XCTSkip("M2 验收只在 AW_ACCEPTANCE=1 时跑（scripts/m2-acceptance.sh）")
        }
        guard let dir = LiveService.modelsDirectory else { throw M2AcceptanceFailure("AW_ACCEPTANCE=1 但没有 AW_MODELS_DIR") }
        for id in LlmModelID.allCases {
            let repo = "models--" + id.huggingFaceRepo.replacingOccurrences(of: "/", with: "--")
            guard FileManager.default.fileExists(atPath: "\(dir)/\(repo)/snapshots") else {
                throw M2AcceptanceFailure("模型目录缺少 \(id.huggingFaceRepo)")
            }
        }
        return dir
    }

    /// 开发用的 OpenAI 兼容端点（只从环境变量来，不写进任何文件）。
    private func endpoint() throws -> (base: String, model: String, key: String) {
        let env = ProcessInfo.processInfo.environment
        guard let base = env["AW_TEST_LLM_BASE_URL"], !base.isEmpty,
              let name = env["AW_TEST_LLM_MODEL"], !name.isEmpty else {
            throw M2AcceptanceFailure("没有 AW_TEST_LLM_BASE_URL / AW_TEST_LLM_MODEL，自动选角没法用 OpenAI 兼容接口")
        }
        return (base, name, env["AW_TEST_LLM_API_KEY"] ?? "")
    }

    /// 和正式 App 一样的 AppModel：真推理服务，渲染引擎外包一层记录器；设置不落盘。
    private func makeModel(out: URL, configure: (AppSettings, MemoryCredentialStore) throws -> Void) rethrows
        -> (AppModel, RecordingTtsEngine, InferenceClient) {
        let settings = AppSettings(defaults: UserDefaults(suiteName: suiteName) ?? .standard, persist: false)
        settings.projectsDirectory = out.appendingPathComponent("projects", isDirectory: true)
        let credentials = MemoryCredentialStore()
        try configure(settings, credentials)
        let box = ServiceConfigBox(settings.serviceConfig)
        let client = InferenceClient(config: { box.value })
        let recorder = RecordingTtsEngine(inner: XpcTtsEngine(client: client))
        let m = AppModel(settings: settings, recents: RecentProjectsStore(fileURL: out.appendingPathComponent("recents.json")),
                         client: client, configBox: box, credentials: credentials, makeEngine: { recorder })
        model = m
        print("M2-INFO 渲染档位：\(settings.renderProfile.summary)；选角：\(settings.castingResolution.choice.title)"
              + "\(settings.castingResolution.choice == .local ? "（\(settings.castingResolution.label)）" : "")")
        return (m, recorder, client)
    }

    private func openAIModel(out: URL) throws -> (AppModel, RecordingTtsEngine, InferenceClient) {
        let ep = try endpoint()
        return try makeModel(out: out) { settings, credentials in
            settings.castingEngine = CastingEngineChoice.openAI.rawValue
            settings.openAIBaseURL = ep.base
            settings.openAIModel = ep.model
            if !ep.key.isEmpty { try credentials.setSecret(ep.key, name: CredentialName.openAIKey) }
        }
    }

    // MARK: - 1. 本机模型评测集

    func testLocalModelsCastingEval() async throws {
        let modelsRoot = try requireAcceptance()
        await LiveService.killLeftovers()
        await LiveService.killLlmLeftovers()
        let fixtures = M2Flow.repoRoot.appendingPathComponent("scripts/fixtures/casting").path
        let client = LiveService.makeClient(modelsRoot: modelsRoot, limit: MemoryLimitBox(16384))
        for llm in [LlmModelID.qwen3_4B, .qwen3_1_7B] {
            let engine = XpcLlmEngine(client: LlmClient(client: client, model: llm))
            let started = Date()
            let items = try await castingEvalFixtures(fixturesDir: fixtures, only: nil, engine: engine)
            let wall = Date().timeIntervalSince(started)
            var tally: [String: (strict: UInt32, variant: UInt32, total: UInt32)] = [:]
            for item in items {
                let lang = String(item.id.prefix { $0 != "-" })
                let t = tally[lang] ?? (0, 0, 0)
                tally[lang] = (t.strict + item.strictHits, t.variant + item.variantHits, t.total + item.total)
                let detail = item.error.map { "失败：\($0)" } ?? "严格 \(item.strictHits)/\(item.total)  参考 \(item.variantHits)/\(item.total)"
                print("M2-EVAL \(llm.rawValue) \(item.id)  \(detail)")
            }
            let pct = { (h: UInt32, t: UInt32) in String(format: "%.1f%%", 100 * Double(h) / Double(max(t, 1))) }
            for (lang, t) in tally.sorted(by: { $0.key < $1.key }) {
                print("M2-EVAL \(llm.rawValue) \(lang)：严格 \(t.strict)/\(t.total) = \(pct(t.strict, t.total))，参考 \(t.variant)/\(t.total) = \(pct(t.variant, t.total))")
            }
            let all = tally.values.reduce((UInt32(0), UInt32(0), UInt32(0))) { ($0.0 + $1.strict, $0.1 + $1.variant, $0.2 + $1.total) }
            let failed = items.filter { $0.error != nil }.count
            print("M2-METRIC eval \(llm.rawValue) 严格 \(all.0)/\(all.2) = \(pct(all.0, all.2))，参考 \(all.1)/\(all.2) = \(pct(all.1, all.2))，"
                  + "失败段 \(failed)，用时 \(String(format: "%.0f", wall)) s")
            XCTAssertEqual(items.count, 20, "\(llm.rawValue) 评测集 20 段")
            XCTAssertGreaterThan(all.2, 0)
        }
    }

    // MARK: - 2. 中英文整本流程

    func testChineseBookMultiVoice() async throws {
        _ = try requireAcceptance()
        await LiveService.killLeftovers()
        let out = try M2Flow.outputDirectory().appendingPathComponent("zh", isDirectory: true)
        try? FileManager.default.removeItem(at: out)
        try FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
        let full = try String(contentsOf: M2Flow.repoRoot.appendingPathComponent("core/testdata/xiyouji-100k.txt"), encoding: .utf8)
        let sample = out.appendingPathComponent("西游记前两回.txt")
        try M2Flow.cut(full, before: "第三回").write(to: sample, atomically: true, encoding: .utf8)
        try await runBook(label: "中文", sample: sample, out: out)
    }

    func testEnglishBookMultiVoice() async throws {
        _ = try requireAcceptance()
        await LiveService.killLeftovers()
        let out = try M2Flow.outputDirectory().appendingPathComponent("en", isDirectory: true)
        try? FileManager.default.removeItem(at: out)
        try FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
        let text = try String(contentsOf: M2Flow.repoRoot.appendingPathComponent("core/testdata/pride-and-prejudice-ch1-3.txt"),
                              encoding: .utf8)
        let sample = out.appendingPathComponent("Pride and Prejudice.txt")
        try text.write(to: sample, atomically: true, encoding: .utf8)
        try await runBook(label: "英文", sample: sample, out: out)
    }

    private func runBook(label: String, sample: URL, out: URL) async throws {
        let (m, recorder, _) = try openAIModel(out: out)
        let run = try await M2Flow.castAndRender(model: m, recorder: recorder, sample: sample, out: out, label: label)
        M2Flow.assertCasting(run)
        let exportRoot = try M2Flow.outputDirectory().appendingPathComponent("export", isDirectory: true)
        let tag = label == "中文" ? "zh" : "en"
        let standard = try await M2Flow.export(run, to: exportRoot.appendingPathComponent("\(tag)-standard"), variant: "标准 24k 单声道") { _ in }
        XCTAssertEqual(standard.sampleRate, 24_000)
        XCTAssertEqual(standard.channels, 1)
        let podcast = try await M2Flow.export(run, to: exportRoot.appendingPathComponent("\(tag)-podcast-48k-stereo"),
                                              variant: "播客 48k 立体声") { e in
            e.settings.loudness = .podcast
            e.settings.sampleRate = .hz48000
            e.settings.channels = .stereo
        }
        XCTAssertEqual(podcast.sampleRate, 48_000)
        XCTAssertEqual(podcast.channels, 2)
        let audio = run.timelines.reduce(0, +)
        print(String(format: "M2-METRIC book %@ %d 章，%u 句（台词 %d），角色 %d，失败句 %u（重试 %d），选角 %.1f s（续跑 %d 次），渲染 %.1f s，音频 %.1f s，合成请求 %d 个",
                     label, run.narrated.count, run.book.total, run.dialogue.count,
                     run.characters.filter { !$0.isNarrator }.count, run.book.failed, run.retried, run.castingSeconds,
                     run.castingResumes, run.renderSeconds, audio, run.calls.count))
        if let a = run.applied {
            print("M2-INFO \(label) 应用选角：新建角色 \(a.createdCharacters)，更新台词 \(a.updatedSegments)，分配声音 \(a.voicesAssigned)")
        }
    }

    // MARK: - 3. 8 GB 档位

    func testEightGigabyteTierEnglishChapterOne() async throws {
        _ = try requireAcceptance()
        await LiveService.killLeftovers()
        await LiveService.killLlmLeftovers()
        let out = try M2Flow.outputDirectory().appendingPathComponent("8gb", isDirectory: true)
        try? FileManager.default.removeItem(at: out)
        try FileManager.default.createDirectory(at: out, withIntermediateDirectories: true)
        let text = try String(contentsOf: M2Flow.repoRoot.appendingPathComponent("core/testdata/pride-and-prejudice-ch1-3.txt"),
                              encoding: .utf8)
        let sample = out.appendingPathComponent("Pride and Prejudice Chapter 1.txt")
        try M2Flow.cut(text, before: "CHAPTER II.").write(to: sample, atomically: true, encoding: .utf8)

        let (m, recorder, client) = makeModel(out: out) { settings, _ in
            settings.memoryLimitMB = LiveService.smallTierMB
            settings.castingEngine = CastingEngineChoice.local.rawValue
        }
        let status = try await client.status()
        print("M2-INFO 8GB 档位：上限 \(LiveService.smallTierMB) MB，TTS \(status.modelID?.rawValue ?? "无")，LLM \(status.llmModelID?.rawValue ?? "无")")
        XCTAssertEqual(status.modelID, .qwen3CustomVoice0_6B, "8 GB 档位用 0.6B 渲染")
        XCTAssertEqual(status.llmModelID, .qwen3_1_7B, "8 GB 档位用本机 1.7B 选角")

        let sampler = ProcessSampler()
        sampler.start()
        let started = Date()
        let run = try await M2Flow.castAndRender(model: m, recorder: recorder, sample: sample, out: out, label: "8GB 英文第 1 章",
                                              abandonOnCastingFailure: true)
        let exportRoot = try M2Flow.outputDirectory().appendingPathComponent("export", isDirectory: true)
        let exported = try await M2Flow.export(run, to: exportRoot.appendingPathComponent("8gb-en-ch1"), variant: "标准 24k 单声道") { _ in }
        let wall = Date().timeIntervalSince(started)
        let report = sampler.stop()

        M2Flow.assertCasting(run, minDistinctVoices: nil, requireEmotion: false)
        XCTAssertEqual(exported.sampleRate, 24_000)
        print(String(format: "M2-METRIC 8gb 采样 %d 次（约 50 ms 一次），LLM 与 TTS 同时存在 %d 次，合计峰值 %d MB（服务 %d、TTS %d、LLM %d），"
                     + "全流程 %.1f s（选角 %.1f s%@，渲染 %.1f s），%u 句，失败 %u，音频 %.1f s",
                     report.samples, report.overlaps, report.peakTotalMB, report.peakServiceMB, report.peakTtsMB, report.peakLlmMB,
                     wall, run.castingSeconds, run.castingFailure == nil ? "" : "，选角失败已放弃", run.renderSeconds, run.book.total, run.book.failed, run.timelines.reduce(0, +)))
        XCTAssertNil(run.castingFailure, "本机 1.7B 选角应能跑完")
        XCTAssertTrue(report.sawLlm, "采样应看到 LLM 工作进程")
        XCTAssertTrue(report.sawTts, "采样应看到 TTS 工作进程")
        XCTAssertEqual(report.overlaps, 0, "LLM 与 TTS 工作进程从未同时存在")
        XCTAssertLessThanOrEqual(report.peakTotalMB, 6144, "服务 + 工作进程合计峰值 ≤ 6 GB")
    }
}
