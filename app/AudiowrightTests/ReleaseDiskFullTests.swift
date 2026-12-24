// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// 磁盘写满：在 /tmp 建一个很小的磁盘映像，跑真实的保存、渲染、导出、下载路径。
// 每项都要报“磁盘空间不足”，腾出空间后原工程能重新打开并继续。用完卸载并删除映像。

import AWCore
import AWInferenceProtocol
import CryptoKit
import SQLite3
import XCTest
@testable import Audiowright

@MainActor
final class ReleaseDiskFullTests: XCTestCase {
    private var disk: SmallDisk!
    private var controller: RenderController?

    override func setUp() async throws { disk = try SmallDisk(megabytes: 24) }

    override func tearDown() async throws {
        await controller?.shutdown()
        controller = nil
        try await disk.eject()
        disk = nil
    }

    private func createProject(sentences: Int) async throws -> URL {
        let source = disk.url.appendingPathComponent("书.txt")
        try TestBooks.big(chapters: 1, sentences: sentences).write(to: source, atomically: true, encoding: .utf8)
        let session = try ImportSession.open(path: source.path)
        let url = disk.url.appendingPathComponent("书.awproj")
        _ = try await session.createProject(dest: url.path, options: ProjectCreateOptions(structure: .flat, language: nil),
                                            listener: SilentProgress(), cancel: CancelToken())
        return url
    }

    private func start(_ store: ProjectStore, engine: any TtsEngine) async {
        let c = RenderController(store: store, engine: engine,
                                 profile: RenderProfile(modelID: .qwen3CustomVoice0_6B, lanes: 1))
        controller = c
        let started = await c.start()
        await c.renderCurrentChapter()
        XCTAssertTrue(started, c.lastError ?? "")
    }

    private func renderAll(_ store: ProjectStore) async throws {
        await controller?.enqueueBook()
        try await waitUntil("全书合成完", timeout: 60) {
            Task { [weak store] in await store?.refreshAllStatuses() }
            return store.bookStatus.map { $0.ready == $0.total && $0.total > 0 } ?? false
        }
    }

    private func assertDatabaseIntact(_ project: URL, line: UInt = #line) {
        var db: OpaquePointer?
        defer { sqlite3_close(db) }
        XCTAssertEqual(sqlite3_open(project.appendingPathComponent("project.sqlite").path, &db), SQLITE_OK, line: line)
        var statement: OpaquePointer?
        defer { sqlite3_finalize(statement) }
        XCTAssertEqual(sqlite3_prepare_v2(db, "PRAGMA integrity_check", -1, &statement, nil), SQLITE_OK, line: line)
        XCTAssertEqual(sqlite3_step(statement), SQLITE_ROW, line: line)
        XCTAssertEqual(sqlite3_column_text(statement, 0).map { String(cString: $0) }, "ok", line: line)
    }

    func testSavingEditKeepsOriginalTextAndReopens() async throws {
        let url = try await createProject(sentences: 6)
        do {
            let store = try await ProjectStore.open(url: url)
            let line = try XCTUnwrap(store.segments.last)
            try disk.fill()
            // 一次写入大于数据库和日志里现有的空页，确保真的要向磁盘申请空间。
            let long = String(repeating: "这一句被改得很长，", count: 60_000)
            let saved = await store.updateText(line.id, long)
            XCTAssertFalse(saved)
            XCTAssertTrue(store.banner?.contains("磁盘空间不足") ?? false, store.banner ?? "没有提示")
            XCTAssertFalse(store.banner?.contains("os error") ?? true)
        }
        try disk.free()
        let store = try await ProjectStore.open(url: url)
        assertDatabaseIntact(url)
        let line = try XCTUnwrap(store.segments.last)
        XCTAssertEqual(line.textRaw, "第1章第6句话在这里。")
        let saved = await store.updateText(line.id, "腾出空间后改好了。")
        XCTAssertTrue(saved, store.banner ?? "")
        XCTAssertEqual(try Project.open(path: url.path).segments(chapterId: XCTUnwrap(store.chapters.first).id,
                                                                 offset: 0, limit: 100).last?.textRaw, "腾出空间后改好了。")
    }

    func testRenderPausesWithoutFailingLinesThenContinues() async throws {
        let url = try await createProject(sentences: 6)
        let store = try await ProjectStore.open(url: url)
        let engine = LoudEngine()
        try disk.fill()
        // 启动时就已写满：不启动，并说清原因。
        let blocked = RenderController(store: store, engine: engine,
                                       profile: RenderProfile(modelID: .qwen3CustomVoice0_6B, lanes: 1))
        let started = await blocked.start()
        XCTAssertFalse(started)
        XCTAssertTrue(blocked.lastError?.contains("磁盘空间不足") ?? false, blocked.lastError ?? "没有提示")
        await blocked.shutdown()
        // 合成到一半写满：暂停等待，不把句子记成失败。
        try disk.free()
        await start(store, engine: engine)
        try disk.fill()
        await controller?.enqueueBook()
        try await waitUntil("因写满暂停", timeout: 30) {
            if case .storageUnavailable = self.controller?.state { true } else { false }
        }
        guard case .storageUnavailable(let message) = controller?.state else { return XCTFail("没有暂停") }
        XCTAssertTrue(message.contains("磁盘空间不足"), message)
        XCTAssertFalse(store.segments.contains { $0.status == .failed })
        await controller?.shutdown()
        controller = nil
        try disk.free()

        assertDatabaseIntact(url)
        let reopened = try await ProjectStore.open(url: url)
        await start(reopened, engine: engine)
        try await renderAll(reopened)
        // 界面里的句子状态由事件异步更新，稍晚于数据库。
        try await waitUntil("每句都就绪") { reopened.segments.allSatisfy { $0.status == .ready } }
    }

    func testExportFailsCleanlyThenSucceeds() async throws {
        let url = try await createProject(sentences: 6)
        let store = try await ProjectStore.open(url: url)
        await start(store, engine: LoudEngine())
        try await renderAll(store)
        let output = disk.url.appendingPathComponent("导出", isDirectory: true)
        try FileManager.default.createDirectory(at: output, withIntermediateDirectories: true)
        try disk.fill()
        let export = ExportController(store: store, directory: output)
        export.start()
        try await waitUntil("导出结束", timeout: 60) { if case .running = export.phase { false } else { true } }
        guard case .failed(let failure) = export.phase else { return XCTFail("写满时不应成功：\(export.phase)") }
        XCTAssertTrue(failure.message.contains("磁盘空间不足"), failure.message)
        let left = try FileManager.default.contentsOfDirectory(atPath: output.path)
        XCTAssertFalse(left.contains { $0.hasSuffix(".m4b") }, "留下了不完整的成品：\(left)")

        try disk.free()
        assertDatabaseIntact(url)
        export.backToForm()
        export.start()
        try await waitUntil("重新导出", timeout: 60) { if case .running = export.phase { false } else { true } }
        guard case .finished(let files) = export.phase else { return XCTFail("腾出空间后应成功：\(export.phase)") }
        XCTAssertTrue(FileManager.default.fileExists(atPath: files[0].path))
    }

    func testDownloadKeepsPartialAndResumes() async throws {
        let payload = Data((0..<(6 << 20)).map { UInt8(truncatingIfNeeded: $0 &* 31) })
        let config = Data("{}".utf8)
        func item(_ path: String, _ data: Data) -> ReleaseDownload.File {
            .init(path: path, size: Int64(data.count), sha256: SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined())
        }
        let plan = ReleaseDownload(repository: "mlx-community/test", revision: String(repeating: "c", count: 40),
                                   files: [item("config.json", config), item("model.safetensors", payload)])
        let fetch: @Sendable (URLRequest) async throws -> ReleaseDownload.Chunk = { request in
            let data = request.url?.lastPathComponent == "config.json" ? config : payload
            let bounds = request.value(forHTTPHeaderField: "Range")!.dropFirst(6).split(separator: "-").compactMap { Int($0) }
            return .init(status: 206, range: "bytes \(bounds[0])-\(bounds[1])/\(data.count)", data: data[bounds[0]...bounds[1]])
        }
        let root = disk.url.appendingPathComponent("models")
        let kept = try await createProject(sentences: 2)
        try disk.fill(leaving: 3 << 20)
        // 开始前就能拦下；这里再假装空间足够，验证写到一半才满的情况。
        do {
            try await plan.install(root: root, fetch: fetch)
            XCTFail("空间不足时不应开始")
        } catch let error as ReleaseDownload.Failure { XCTAssertTrue(error.localizedDescription.contains("还差")) }
        do {
            try await plan.install(root: root, chunkSize: 1 << 20, available: { _ in nil }, fetch: fetch)
            XCTFail("写满时不应成功")
        } catch let error as ReleaseDownload.Failure {
            XCTAssertTrue(error.localizedDescription.contains("磁盘空间不足"), error.localizedDescription)
        }
        XCTAssertNil(ReleaseStorage.snapshot(root: root, repository: plan.repository, revision: plan.revision))
        XCTAssertGreaterThan(ReleaseStorage.residues(root: root).first?.bytes ?? 0, 1 << 20)

        try disk.free()
        let outcome = try await plan.install(root: root, chunkSize: 1 << 20, fetch: fetch)
        XCTAssertEqual(outcome, .downloaded)
        XCTAssertNoThrow(try Project.open(path: kept.path))
    }
}

/// 每句返回 10 秒不可压缩的声音，写缓存时必然要新占磁盘。
private final class LoudEngine: TtsEngine, @unchecked Sendable {
    func synthesize(req: TtsRequest) async throws -> TtsAudio {
        var seed: UInt32 = 1
        let samples = (0..<72_000).map { _ -> Float in
            seed = seed &* 1_664_525 &+ 1_013_904_223
            return (Float(seed >> 8) / Float(1 << 24) - 0.5) * 0.4
        }
        return TtsAudio(sampleRate: 24_000, modelId: "qwen3-tts-0.6b-customvoice-8bit",
                        pcmF32le: samples.withUnsafeBufferPointer { Data(buffer: $0) })
    }
}
