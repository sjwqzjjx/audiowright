// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import XCTest

/// 记录建项目进度回调。回调来自 Rust 的后台线程，所以加锁。
private final class ProgressRecorder: ImportProgressListener, @unchecked Sendable {
    private let lock = NSLock()
    private var calls: [(UInt32, UInt32, UInt64)] = []

    func onProgress(doneChapters: UInt32, totalChapters: UInt32, chars: UInt64) {
        lock.lock()
        defer { lock.unlock() }
        calls.append((doneChapters, totalChapters, chars))
    }

    var last: (UInt32, UInt32, UInt64)? {
        lock.lock()
        defer { lock.unlock() }
        return calls.last
    }
}

/// Swift 端走完“打开 → 编辑预览 → 建项目 → 打开项目 → 读句子”。
final class ImportProjectFlowTests: XCTestCase {
    private var dir: URL!

    override func setUpWithError() throws {
        dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("aw-import-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: dir)
    }

    private func writeBook() throws -> String {
        let text = "第一卷\n第一章 开始\n甲说：“你好。”\n乙。\n第二章 继续\n丙。\n第二卷\n第三章 结束\n丁。\n"
        let url = dir.appendingPathComponent("书.txt")
        try text.write(to: url, atomically: true, encoding: .utf8)
        return url.path
    }

    func testImportEditCreateOpenRead() async throws {
        let session = try ImportSession.open(path: try writeBook())
        let preview = session.preview()
        XCTAssertTrue(preview.hasVolumes)
        XCTAssertEqual(preview.volumeCount, 2)
        XCTAssertEqual(preview.chapterCount, 3)

        let second = try XCTUnwrap(preview.nodes.first { $0.title == "第二章 继续" })
        let merged = try session.mergeIntoPrevious(nodeId: second.id)
        XCTAssertEqual(merged.chapterCount, 2)
        let renamed = try session.rename(nodeId: merged.nodes[1].id, title: "开篇")
        XCTAssertEqual(renamed.nodes[1].title, "开篇")

        let dest = dir.appendingPathComponent("书.awproj").path
        let recorder = ProgressRecorder()
        let summary = try await session.createProject(
            dest: dest,
            options: ProjectCreateOptions(structure: .volumes, language: nil),
            listener: recorder,
            cancel: CancelToken()
        )
        XCTAssertEqual(summary.chapterCount, 2)
        XCTAssertEqual(recorder.last?.0, 2)
        XCTAssertEqual(recorder.last?.1, 2)

        let project = try Project.open(path: dest)
        XCTAssertEqual(try project.summary(), summary)
        let chapters = try project.chapters()
        XCTAssertEqual(chapters.first?.title, "开篇")
        let segments = try project.segments(chapterId: chapters[0].id, offset: 0, limit: 100)
        XCTAssertEqual(segments.first?.kind, .heading)
        XCTAssertEqual(segments.first?.paraIdx, 0)
        XCTAssertTrue(segments.contains { $0.kind == .dialogue })
        XCTAssertTrue(segments.dropFirst().allSatisfy { $0.paraIdx >= 1 })
    }

    func testOpenMissingProjectThrowsNotFound() {
        let missing = dir.appendingPathComponent("没有.awproj").path
        XCTAssertThrowsError(try Project.open(path: missing)) { error in
            guard case ProjectError.NotFound(let message) = error else {
                return XCTFail("应为 NotFound：\(error)")
            }
            XCTAssertFalse(message.isEmpty)
        }
    }
}
