// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// 诊断包：必须不含书的正文、书名、文件路径、接口地址和任何密钥。

import AWCore
import XCTest
@testable import Audiowright

@MainActor
final class DiagnosticsTests: XCTestCase {
    private var tmp: TempDir!
    private var suiteName = ""
    private var model: AppModel?

    override func setUp() async throws {
        tmp = try TempDir("aw-diag")
        suiteName = "aw-diag-\(UUID().uuidString)"
    }

    override func tearDown() async throws {
        await model?.closeProject()
        model = nil
        UserDefaults(suiteName: suiteName)?.removePersistentDomain(forName: suiteName)
        tmp = nil
    }

    func testDiagnosticsZipHasNoBookTextNoTitleNoKeysNoAddresses() async throws {
        let secrets = MemoryCredentialStore()
        let keys = ["sk-diag-SECRET-0001", "appid-SECRET-0002", "token-SECRET-0003"]
        try secrets.setSecret(keys[0], name: CredentialName.openAIKey)
        try secrets.setSecret(keys[1], name: CredentialName.volcAppID)
        try secrets.setSecret(keys[2], name: CredentialName.volcToken)
        let settings = AppSettings(defaults: UserDefaults(suiteName: suiteName)!, persist: false)
        settings.memoryLimitMB = 4_000
        settings.maxLanes = 1
        settings.openAIBaseURL = "https://llm.private-host.example/v1"
        settings.openAIModel = "secret-model-name"
        settings.volcEndpoint = "https://tts.private-host.example/api/v1/tts"
        let engine = FakeEngine(delay: .milliseconds(5))
        let m = AppModel(settings: settings, recents: RecentProjectsStore(fileURL: tmp.url.appendingPathComponent("r.json")),
                         client: nil, configBox: ServiceConfigBox(settings.serviceConfig), credentials: secrets,
                         makeEngine: { engine })
        model = m
        let text = "第一章 秘密花园\n" + CastingFlowTests.book.split(separator: "\n").dropFirst().joined(separator: "\n") + "\n"
        let url = try await tmp.createProject(text)
        await m.open(url: url)
        let store = try XCTUnwrap(m.project)
        try await waitUntil("合成几句") { store.segments.contains { $0.status == .ready } }
        await m.renderer?.enqueueBook()

        let out = tmp.url.appendingPathComponent("diag-out")
        let zip = try await Diagnostics.export(model: m, to: out)
        XCTAssertTrue(FileManager.default.fileExists(atPath: zip.path))
        let unzipped = tmp.url.appendingPathComponent("unzipped")
        try await Diagnostics.run("/usr/bin/ditto", ["-x", "-k", zip.path, unzipped.path])

        var contents = ""
        let files = FileManager.default.enumerator(at: unzipped, includingPropertiesForKeys: nil)?
            .compactMap { $0 as? URL }.filter { !$0.hasDirectoryPath } ?? []
        XCTAssertEqual(Set(files.map(\.lastPathComponent)),
                       ["environment.txt", "settings.txt", "book.txt", "renderer.txt", "events.txt"])
        for file in files { contents += try String(contentsOf: file, encoding: .utf8) }
        XCTAssertTrue(contents.contains("segment_ready"), "应该有事件记录")

        // 正文：每一句（去掉引号后取前 4 个字）都不能出现
        let sentences = store.segments.map(\.textRaw).filter { $0.count >= 4 }
        XCTAssertFalse(sentences.isEmpty)
        for s in sentences {
            let probe = String(s.filter { !"“”\"".contains($0) }.prefix(4))
            XCTAssertFalse(contents.contains(probe), "诊断包里出现了正文：\(probe)")
        }
        for forbidden in keys + ["秘密花园", store.summary.title, "private-host", "secret-model-name",
                                 url.path, tmp.url.path, NSHomeDirectory()] {
            XCTAssertFalse(contents.contains(forbidden), "诊断包里出现了不该有的内容：\(forbidden)")
        }
    }

    func testEventLogKeepsNoText() {
        var log = RenderEventLog()
        log.record(.segmentRenderFailed(segmentId: 1, chapterId: 2, message: "正文片段 /Users/x/书", willRetry: false))
        log.record(.cloudVoiceBlocked(segments: 3, message: "说明"))
        XCTAssertEqual(log.lines.count, 2)
        XCTAssertFalse(log.lines.joined().contains("正文片段"))
        XCTAssertFalse(log.lines.joined().contains("/Users"))
        for _ in 0..<(RenderEventLog.capacity + 10) { log.record(.idle) }
        XCTAssertEqual(log.lines.count, RenderEventLog.capacity)
    }
}
