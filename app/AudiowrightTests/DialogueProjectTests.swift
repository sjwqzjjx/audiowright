// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SQLite3
import XCTest
@testable import Audiowright

private final class DialogueTestEngine: TtsEngine, CoreEventListener {
    func onEvent(event: CoreEvent) {}

    func synthesize(req: TtsRequest) async throws -> TtsAudio {
        // 首尾各半秒静音，拼接时应裁掉。
        let voice = (0..<9600).map { Float(sin(Double($0) * 0.12) * 0.2) }
        let quiet = [Float](repeating: 0, count: 12_000)
        let frames = quiet + voice + quiet
        return TtsAudio(sampleRate: 24_000, modelId: "qwen3-tts-0.6b-customvoice-8bit",
                        pcmF32le: frames.withUnsafeBytes { Data($0) })
    }
}

final class DialogueProjectTests: XCTestCase {
    func testAnchoredProjectWithRealRendererCacheAndStaleCommit() async throws {
        let directory = try TempDir("aw-dialogue-project")
        let url = try await directory.createProject("第一章 茶馆\n“等了很久？”\n“刚刚到。”\n“先喝点茶吧。”\n“好。”\n第二章 路上\n落雨了。\n")
        let project = try Project.open(path: url.path)
        let chapter = try XCTUnwrap(project.chapters().first)
        let context = DialogueProject(project: project, url: url, chapter: chapter.id)
        let rows = try context.scenes().flatMap(\.rows)
        XCTAssertGreaterThanOrEqual(rows.count, 4)
        guard rows.count >= 4 else { return }
        try project.saveScene(start: rows[0].id, place: "茶馆", moment: "午后", people: "甲乙", locked: true)
        try project.saveScene(start: rows[3].id, place: "门外", moment: "", people: "", locked: true)
        let first = try XCTUnwrap(context.scenes().first)
        XCTAssertEqual(first.rows.count, 3)
        let ids = first.rows.map(\.id)
        XCTAssertThrowsError(try context.batch(scene: first.id, ids: ids))
        let engine = DialogueTestEngine()
        let config = RendererConfig(concurrency: 1, voiceIdDefault: "qwen3:Vivian", lookahead: 4,
                                    modelProfile: "qwen3-tts-0.6b-customvoice-8bit", startPaused: false,
                                    cloudPaused: true, cloneModelProfile: nil)
        let renderer = try Renderer.start(project: project, engine: engine, listener: engine, config: config)
        _ = try renderer.enqueueChapter(chapterId: chapter.id)
        for _ in 0..<150 {
            if try ids.allSatisfy({ try project.segmentAudioPath(segmentId: $0) != nil }) { break }
            try await Task.sleep(for: .milliseconds(30))
        }
        await renderer.shutdown()
        let batch = try context.batch(scene: first.id, ids: ids)
        // 原始成品 1.4 秒。裁掉首尾静音，句间留停顿，和正文章节一致。
        XCTAssertTrue(batch.clips.allSatisfy { (19_200..<48_000).contains($0.count) }, "\(batch.clips.map(\.count))")
        XCTAssertTrue(batch.leads.dropFirst().allSatisfy { $0 > 0 }, "\(batch.leads)")
        XCTAssertThrowsError(try context.batch(scene: first.id, ids: ids + [rows[3].id]))
        let master = try DialogueMaster.assembled(batch.lines, clips: batch.clips, leads: batch.leads)
        XCTAssertEqual(master.samples.count, batch.clips.map(\.count).reduce(0, +) + batch.leads.reduce(0, +))
        try context.commit(master, scene: first.id, ids: ids)
        XCTAssertEqual(try batch.store.load()?.lines, batch.lines)
        _ = try project.setSegmentVoiceOverride(segmentId: ids[1], voiceId: "qwen3:Ryan")
        XCTAssertThrowsError(try context.commit(master, scene: first.id, ids: ids))
        XCTAssertEqual(try batch.store.load()?.cuts, master.cuts)
        let reopened = try Project.open(path: url.path)
        let second = DialogueProject(project: reopened, url: url, chapter: chapter.id)
        XCTAssertEqual(try second.archive(scene: first.id, ids: ids).load()?.lines, master.lines)
        XCTAssertThrowsError(try second.archive(scene: first.id, ids: ids + [rows[3].id]))
    }

    /// 升级前生成的句子没有清单，照样可用，状态也不变（不会触发重做和计费）。
    func testReadyLinesWithoutManifestStayUsable() async throws {
        let directory = try TempDir("aw-dialogue-legacy")
        let url = try await directory.createProject("第一章 茶馆\n“等了很久？”\n“刚刚到。”\n第二章 路上\n落雨了。\n")
        let project = try Project.open(path: url.path)
        let chapter = try XCTUnwrap(project.chapters().first)
        let context = DialogueProject(project: project, url: url, chapter: chapter.id)
        let scene = try XCTUnwrap(context.scenes().first)
        let ids = scene.rows.map(\.id)
        let engine = DialogueTestEngine()
        let renderer = try Renderer.start(project: project, engine: engine, listener: engine,
            config: RendererConfig(concurrency: 1, voiceIdDefault: "qwen3:Vivian", lookahead: 4,
                                   modelProfile: "qwen3-tts-0.6b-customvoice-8bit", startPaused: false,
                                   cloudPaused: true, cloneModelProfile: nil))
        _ = try renderer.enqueueChapter(chapterId: chapter.id)
        for _ in 0..<150 {
            if try ids.allSatisfy({ try project.segmentAudioPath(segmentId: $0) != nil }) { break }
            try await Task.sleep(for: .milliseconds(30))
        }
        await renderer.shutdown()
        try Self.dropManifests(url)
        XCTAssertNil(try project.renderManifest(segmentId: ids[0]))
        let batch = try context.batch(scene: scene.id, ids: ids)
        XCTAssertEqual(batch.lines.count, ids.count)
        XCTAssertEqual(batch.lines[0].parameters["model"], DialogueProject.unknown)
        try context.commit(DialogueMaster.assembled(batch.lines, clips: batch.clips, leads: batch.leads),
                           scene: scene.id, ids: ids)
        XCTAssertTrue(try ids.allSatisfy { try project.segment(id: $0).status == .ready })
    }

    private static func dropManifests(_ url: URL) throws {
        let files = try FileManager.default.contentsOfDirectory(at: url, includingPropertiesForKeys: nil)
        let path = try XCTUnwrap(files.first { ["sqlite", "db", "sqlite3"].contains($0.pathExtension) }).path
        var db: OpaquePointer?
        XCTAssertEqual(sqlite3_open(path, &db), SQLITE_OK)
        defer { sqlite3_close(db) }
        sqlite3_busy_timeout(db, 3000)
        XCTAssertEqual(sqlite3_exec(db, "DELETE FROM render_manifest", nil, nil, nil), SQLITE_OK,
                       String(cString: sqlite3_errmsg(db)))
    }
}
