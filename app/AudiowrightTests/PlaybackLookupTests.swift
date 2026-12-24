// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import XCTest
@testable import Audiowright

/// 播放判定的后台快照：读库失败不当成“找不到”；过期的“已就绪”不采信；渲染事件和改字及时更新；
/// 旧快照会清理，关闭项目时清空。
@MainActor
final class PlaybackLookupTests: XCTestCase {
    private var tmp: TempDir!
    private var controller: RenderController?

    override func setUp() async throws { tmp = try TempDir("aw-playback-lookup") }

    override func tearDown() async throws {
        await controller?.shutdown()
        controller = nil
        tmp = nil
    }

    /// 云端已暂停、第二章（没加载）第一句用云端声音：判定要读快照。
    private func make() async throws -> (ProjectStore, RenderController, Int64) {
        let url = try await tmp.createProject(TestBooks.big(chapters: 2, sentences: 4))
        let store = try await ProjectStore.open(url: url)
        let c = RenderController(store: store, engine: FakeEngine(),
                                 profile: RenderProfile(modelID: .qwen3CustomVoice0_6B, lanes: 2))
        controller = c
        let started = await c.start()
        await c.renderCurrentChapter()
        XCTAssertTrue(started, c.lastError ?? "")
        let other = try XCTUnwrap(try store.project.previewPlan().last?.segmentIds.first)
        XCTAssertNil(store.segment(other))
        await store.setVoiceOverride(other, try XCTUnwrap(VoiceCatalog.cloud.first?.id))
        c.handle([.cloudPaused(reason: .unavailable, detail: "测试", limitedRequests: 0)])
        return (store, c, other)
    }

    func testReadErrorIsNotReportedAsMissing() {
        guard case .failed = PlaybackLookup.read({ throw ProjectError.Io(message: "库忙") }) else {
            return XCTFail("读库失败不应当成找不到")
        }
        guard case .missing = PlaybackLookup.read({ throw ProjectError.NotFound(message: "没有") }) else {
            return XCTFail("找不到应单独区分")
        }
    }

    func testFailedSnapshotAsksToRetry() async throws {
        let (_, c, id) = try await make()
        c.playbackLookup[id] = PlaybackLookup(state: .failed, fetchedAt: .now)
        XCTAssertEqual(c.playbackBlockedReason(id), RenderController.playbackLookupFailedText)
    }

    func testReadyEventUpdatesSnapshotAndExpiredReadyIsNotTrusted() async throws {
        let (store, c, id) = try await make()
        await c.preparePlaybackChecks([id])
        XCTAssertTrue(c.playbackBlockedReason(id)?.contains("云端") == true)
        let chapter = try XCTUnwrap(store.chapters.last?.id)
        c.handle([.segmentReady(segmentId: id, chapterId: chapter, durationMs: 100, cached: false)])
        XCTAssertNil(c.playbackBlockedReason(id), "合成完成事件应直接改成就绪")
        // 改字 / 切章后快照过期：过期的“已就绪”可能已经过时，先重读再放行
        c.focus(chapter: store.selectedChapterID)
        XCTAssertEqual(c.playbackBlockedReason(id), RenderController.playbackLookupPendingText)
    }

    func testOldSnapshotsArePrunedAndShutdownClears() async throws {
        let (_, c, id) = try await make()
        c.playbackLookup[-1] = PlaybackLookup(state: .missing, fetchedAt: .now - .seconds(120))
        await c.preparePlaybackChecks([id])
        XCTAssertNil(c.playbackLookup[-1], "很久没读的快照应清掉")
        XCTAssertNotNil(c.playbackLookup[id])
        await c.shutdown()
        controller = nil
        XCTAssertTrue(c.playbackLookup.isEmpty)
    }
}
