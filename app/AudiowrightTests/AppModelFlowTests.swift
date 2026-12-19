// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// AppModel 级流程：打开项目、换声音、改设置、切章、关闭（真 Rust 核心 + 临时项目 + 假引擎）。

import AWCore
import XCTest
@testable import Audiowright

@MainActor
final class AppModelFlowTests: XCTestCase {
    private var tmp: TempDir!
    private var suiteName = ""
    private var model: AppModel?

    override func setUp() async throws {
        tmp = try TempDir("aw-app-flow")
        suiteName = "aw-flow-\(UUID().uuidString)"
    }

    override func tearDown() async throws {
        await model?.closeProject()
        model = nil
        UserDefaults(suiteName: suiteName)?.removePersistentDomain(forName: suiteName)
        tmp = nil
    }

    /// 不连推理服务、不写用户偏好；所有渲染器共用同一个假引擎，便于数请求。
    private func makeModel(_ engine: FakeEngine, memoryLimitMB: Int = 4_000) -> AppModel {
        let settings = AppSettings(defaults: UserDefaults(suiteName: suiteName)!, persist: false)
        settings.memoryLimitMB = memoryLimitMB
        settings.maxLanes = 2
        let recents = RecentProjectsStore(fileURL: tmp.url.appendingPathComponent("recents.json"))
        let m = AppModel(settings: settings, recents: recents, client: nil,
                         configBox: ServiceConfigBox(settings.serviceConfig), makeEngine: { engine })
        model = m
        return m
    }

    private func openBook(_ text: String, engine: FakeEngine, memoryLimitMB: Int = 4_000) async throws
        -> (AppModel, ProjectStore) {
        let m = makeModel(engine, memoryLimitMB: memoryLimitMB)
        await m.open(url: try await tmp.createProject(text))
        let store = try XCTUnwrap(m.project, m.banner ?? "项目没有打开")
        return (m, store)
    }

    /// 有正文的句子（停顿、空白句不调引擎）。
    private func spokenTexts(_ store: ProjectStore) -> [String] {
        store.segments.map(\.textSpoken).filter { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
    }

    // MARK: - C1 换声音

    func testChangeVoiceMidChapterRerendersEverySentenceWithNewVoice() async throws {
        let engine = FakeEngine(delay: .milliseconds(40))
        let (m, store) = try await openBook(TestBooks.big(chapters: 1, sentences: 40), engine: engine)
        try await waitUntil("先合成几句") { store.segments.filter { $0.status == .ready }.count >= 4 }
        await m.setVoice("qwen3:ryan")
        XCTAssertEqual(store.voiceID, "qwen3:ryan")
        try await waitUntil("换声音后全部就绪", timeout: 40) {
            !store.segments.isEmpty && store.segments.allSatisfy { $0.status == .ready }
        }
        let ryan = Set(engine.requests.filter { $0.voiceId == "qwen3:ryan" }.map(\.text))
        let missing = spokenTexts(store).filter { !ryan.contains($0) }
        XCTAssertEqual(missing, [], "这些句子没有按新声音重新合成")
    }
}
