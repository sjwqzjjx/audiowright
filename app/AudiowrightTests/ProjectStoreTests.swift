// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import XCTest
@testable import Audiowright

@MainActor
final class ProjectStoreTests: XCTestCase {
    private var tmp: TempDir!

    override func setUp() async throws { tmp = try TempDir("aw-project-store") }
    override func tearDown() async throws { tmp = nil }

    private func open(_ text: String, structure: ProjectStructure = .flat) async throws -> ProjectStore {
        try await ProjectStore.open(url: try await tmp.createProject(text, structure: structure))
    }

    func testOpenSelectsFirstBodyChapter() async throws {
        let store = try await open(TestBooks.small, structure: .volumes)
        XCTAssertEqual(store.summary.chapterCount, 3)
        XCTAssertEqual(store.volumes.count, 2)
        let first = try XCTUnwrap(store.chapters.first { $0.kind == .body && $0.narrate })
        XCTAssertEqual(store.selectedChapterID, first.id)
        XCTAssertFalse(store.segments.isEmpty)
        XCTAssertEqual(store.voiceID, VoiceCatalog.defaultID)
    }

    func testPagingLoadsTwoHundredAtATime() async throws {
        let store = try await open(TestBooks.big(chapters: 2, sentences: 450))
        let chapter = try XCTUnwrap(store.chapters.first { $0.id == store.selectedChapterID })
        XCTAssertEqual(store.segments.count, 200)
        XCTAssertTrue(store.hasMore)
        await store.loadNextPage()
        XCTAssertEqual(store.segments.count, 400)
        await store.loadNextPage()
        XCTAssertEqual(store.segments.count, Int(chapter.segmentCount))
        XCTAssertFalse(store.hasMore)
        await store.loadNextPage()
        XCTAssertEqual(store.segments.count, Int(chapter.segmentCount))
        XCTAssertEqual(Set(store.segments.map(\.id)).count, store.segments.count, "分页有重复")
    }

    func testSelectChapterResetsPage() async throws {
        let store = try await open(TestBooks.big(chapters: 2, sentences: 10))
        let second = store.chapters[1]
        await store.selectChapter(second.id)
        XCTAssertEqual(store.selectedChapterID, second.id)
        XCTAssertTrue(store.segments.allSatisfy { $0.chapterId == second.id })
    }

    func testApplyEventsUpdatesStatusAndReason() async throws {
        let store = try await open(TestBooks.small)
        let seg = try XCTUnwrap(store.segments.last)
        store.apply([.segmentStarted(segmentId: seg.id, chapterId: seg.chapterId)])
        XCTAssertEqual(store.segment(seg.id)?.status, .rendering)
        store.apply([.segmentRenderFailed(segmentId: seg.id, chapterId: seg.chapterId, message: "爆了", willRetry: false)])
        XCTAssertEqual(store.segment(seg.id)?.status, .failed)
        XCTAssertEqual(store.failureReasons[seg.id], "爆了")
        store.apply([.segmentReady(segmentId: seg.id, chapterId: seg.chapterId, durationMs: 100, cached: false)])
        XCTAssertEqual(store.segment(seg.id)?.status, .ready)
        XCTAssertNil(store.failureReasons[seg.id])
        store.apply([.segmentReady(segmentId: 999_999, chapterId: 1, durationMs: 1, cached: true), .idle])
    }

    func testUpdateTextReplacesSegment() async throws {
        let store = try await open(TestBooks.big(chapters: 1, sentences: 5))
        let before = store.segments.count
        let target = store.segments[2]
        let ok = await store.updateText(target.id, "改成第一句。又多了一句。")
        XCTAssertTrue(ok)
        XCTAssertEqual(store.segments.count, before + 1)
        XCTAssertEqual(store.segments[2].textRaw, "改成第一句。")
        XCTAssertEqual(store.segments[3].textRaw, "又多了一句。")
    }

    func testSetSpokenTextMarksOverride() async throws {
        let store = try await open(TestBooks.big(chapters: 1, sentences: 5))
        let target = store.segments[1]
        let ok = await store.setSpokenText(target.id, "朗读这几个字")
        XCTAssertTrue(ok)
        let updated = try XCTUnwrap(store.segment(target.id))
        XCTAssertTrue(updated.spokenOverride)
        XCTAssertEqual(updated.textSpoken, "朗读这几个字")
    }

    func testSetStructurePersists() async throws {
        let url = try await tmp.createProject(TestBooks.small, structure: .volumes)
        let store = try await ProjectStore.open(url: url)
        await store.setStructure(.flat)
        XCTAssertEqual(store.structure, .flat)
        let again = try await ProjectStore.open(url: url)
        XCTAssertEqual(again.structure, .flat)
    }

    func testSetVoicePersists() async throws {
        let url = try await tmp.createProject(TestBooks.small)
        let store = try await ProjectStore.open(url: url)
        let ok = await store.setVoice("qwen3:serena")
        XCTAssertTrue(ok)
        XCTAssertEqual(store.voiceID, "qwen3:serena")
        let again = try await ProjectStore.open(url: url)
        XCTAssertEqual(again.voiceID, "qwen3:serena")
    }

    func testOpenMissingThrowsChineseMessage() async throws {
        do {
            _ = try await ProjectStore.open(url: tmp.url.appendingPathComponent("没有.awproj"))
            XCTFail("应抛错")
        } catch {
            XCTAssertTrue(CoreErrorText.message(error).contains("找不到"))
        }
    }

    func testEventStormStatusRefreshIsThrottled() async throws {
        let store = try await open(TestBooks.big(chapters: 2, sentences: 30))
        let segs = store.segments
        let base = store.statusQueryCount
        for i in 0..<20 {
            let s = segs[i]
            store.apply([.segmentStarted(segmentId: s.id, chapterId: s.chapterId),
                         .segmentReady(segmentId: s.id, chapterId: s.chapterId, durationMs: 100, cached: false),
                         .progress(queuedSegments: 30, readySegments: UInt32(i), failedSegments: 0)])
            try await Task.sleep(for: .milliseconds(50))
        }
        try await Task.sleep(for: .milliseconds(1_300))
        XCTAssertLessThanOrEqual(store.statusQueryCount - base, 3, "每批事件都在重新聚合进度")
    }

    func testBookStatusMatchesCoreAfterRefresh() async throws {
        let store = try await open(TestBooks.small, structure: .volumes)
        let project = store.project
        let core = try await Task.detached { try project.bookRenderStatus() }.value
        XCTAssertEqual(store.bookStatus, core)
    }

    func testVolumeProgressIgnoresUnnarratedChapters() async throws {
        let store = try await open(TestBooks.small, structure: .volumes)
        let volume = try XCTUnwrap(store.volumes.first)
        let chapters = store.chapters(in: volume.id)
        XCTAssertEqual(chapters.count, 2)
        let body = try XCTUnwrap(chapters.first)
        let skipped = try XCTUnwrap(chapters.last)
        try store.project.setChapterNarrate(chapterId: skipped.id, narrate: false)
        store.chapters = try store.project.chapters()
        XCTAssertEqual(store.volumeStatus(volume.id), try store.project.volumeRenderStatus(volumeId: volume.id))

        // 模拟正文全部就绪，不朗读的章仍有待合成句。
        var status = try XCTUnwrap(store.chapterStatus[body.id])
        XCTAssertGreaterThan(status.total, 0)
        status.ready = status.total
        status.estRemainingMs = 0
        store.chapterStatus[body.id] = status
        XCTAssertEqual(store.volumeStatus(volume.id).readyFraction, 1)
    }

    /// 播放高亮跑到还没读入的分页时，先补读到那一句。
    func testEnsureLoadedPagesUntilSegment() async throws {
        let store = try await open(TestBooks.big(chapters: 1, sentences: 450))
        let chapter = try XCTUnwrap(store.selectedChapterID)
        XCTAssertEqual(store.segments.count, 200)
        let project = store.project
        let far = try await Task.detached { try project.segments(chapterId: chapter, offset: 420, limit: 1) }.value[0]
        let found = await store.ensureLoaded(far.id)
        XCTAssertTrue(found)
        XCTAssertNotNil(store.segment(far.id))
        XCTAssertGreaterThan(store.segments.count, 400)
        let missing = await store.ensureLoaded(-5)
        XCTAssertFalse(missing, "不在本章的句子：读完为止，返回 false")
    }
}
