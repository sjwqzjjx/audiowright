// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import XCTest
@testable import Audiowright

@MainActor
final class MixStudioTests: XCTestCase {
    func testInsertReplaceUndoAndNoNewSpeech() async throws {
        let tmp = try TempDir("aw-mix")
        let url = try await tmp.createProject(TestBooks.big(chapters: 1, sentences: 6))
        let store = try await ProjectStore.open(url: url)
        let chapter = try XCTUnwrap(store.chapters.first(where: { $0.narrate })?.id)
        await store.selectChapter(chapter)
        let first = try XCTUnwrap(store.segments.first?.id)
        let before = store.segments
        let assets = try await SoundLibrary.shared.load(projectURL: url)
        let rain = try XCTUnwrap(assets.first(where: { $0.kind == "ambience" }))
        let door = try XCTUnwrap(assets.first(where: { $0.kind == "sfx" }))
        let session = MixSession(store: store, chapter: chapter)
        await session.reload()
        await session.insert(rain, at: first)
        XCTAssertNil(session.error)
        let original = try XCTUnwrap(session.clips.first)
        XCTAssertEqual(original.first, first)
        XCTAssertTrue(original.settings.looping)
        XCTAssertEqual(original.settings.rangeMode, "scene")
        XCTAssertEqual(original.settings.duckDb, 4)
        await session.replace(original, with: door)
        XCTAssertEqual(session.clips.first?.settings.fingerprint, door.fingerprint)
        await session.replay(redo: false)
        XCTAssertEqual(session.clips.first?.settings.fingerprint, rain.fingerprint)
        await session.replay(redo: true)
        XCTAssertEqual(session.clips.count, 1)
        await store.reloadLoadedSegments()
        XCTAssertEqual(store.segments, before)
        let reopened = try Project.open(path: url.path)
        XCTAssertEqual(try reopened.mixClips(chapterId: chapter).first?.id, original.id)
    }

    private func session(_ tmp: TempDir, chapters: Int = 1) async throws -> (ProjectStore, MixSession, [Int64]) {
        let store = try await ProjectStore.open(url: try await tmp.createProject(TestBooks.big(chapters: chapters, sentences: 6)))
        let chapter = try XCTUnwrap(store.chapters.first(where: { $0.narrate })?.id)
        await store.selectChapter(chapter)
        let session = MixSession(store: store, chapter: chapter)
        await session.reload()
        return (store, session, store.segments.map(\.id))
    }

    /// 没应用的参数按音轨保存：换音轨、刷新、改别的音轨都不丢；撤销到这条音轨时作废。
    func testDraftsSurviveSwitchingAndReload() async throws {
        let tmp = try TempDir("aw-mix-draft")
        let (store, session, ids) = try await session(tmp)
        try TestSound.add(to: store, at: ids[0], name: "甲")
        try TestSound.add(to: store, at: ids[1], name: "乙")
        await session.reload()
        let (a, b) = (session.clips[0], session.clips[1])
        var draft = session.draft(for: a)
        draft.settings.gainDb = -20
        session.keep(draft, for: a)
        session.selected = b.id
        await session.reload()
        XCTAssertEqual(session.draft(for: a), draft)

        var other = MixSession.Draft(b).settings
        other.pan = 1
        await session.save(b.id, first: b.first, last: b.last, settings: other)
        XCTAssertNil(session.error)
        XCTAssertEqual(session.draft(for: a), draft, "应用另一条音轨不影响这条的草稿")
        XCTAssertEqual(try store.project.mixClips(chapterId: session.chapter).first?.settings.gainDb, a.settings.gainDb)

        await session.applyDrafts()
        XCTAssertTrue(session.drafts.isEmpty)
        XCTAssertEqual(try store.project.mixClips(chapterId: session.chapter).first?.settings.gainDb, -20)

        let applied = try XCTUnwrap(session.clips.first { $0.id == a.id })
        draft = session.draft(for: applied)
        draft.settings.pan = -1
        session.keep(draft, for: applied)
        await session.replay(redo: false)
        XCTAssertTrue(session.drafts.isEmpty, "撤销改了这条音轨，旧草稿作废")
    }

    /// 主窗口换到别的章，混音窗口仍改自己的那一章。
    func testSessionKeepsItsChapterWhenSelectionMoves() async throws {
        let tmp = try TempDir("aw-mix-chapter")
        let (store, session, ids) = try await session(tmp, chapters: 2)
        try TestSound.add(to: store, at: ids[0], name: "甲")
        await session.reload()
        let other = try XCTUnwrap(store.chapters.last(where: { $0.narrate })?.id)
        XCTAssertNotEqual(other, session.chapter)
        await store.selectChapter(other)
        let clip = try XCTUnwrap(session.clips.first)
        var settings = clip.settings
        settings.gainDb = -9
        let saved = await session.save(clip.id, first: clip.first, last: clip.last, settings: settings)
        XCTAssertEqual(saved, clip.id)
        XCTAssertNil(session.error)
        XCTAssertEqual(try store.project.mixClips(chapterId: session.chapter).first?.settings.gainDb, -9)
        XCTAssertTrue(try store.project.mixClips(chapterId: other).isEmpty)
    }

    /// 插入返回新音轨 id，附加增益叠加在默认值上并限制在允许范围内。
    func testInsertReturnsIdAndClampsGain() async throws {
        let tmp = try TempDir("aw-mix-gain")
        let (store, session, ids) = try await session(tmp)
        let assets = try await SoundLibrary.shared.load(projectURL: store.url)
        let door = try XCTUnwrap(assets.first(where: { $0.kind == "sfx" }))
        let base = MixSession.initial(door).gainDb
        for (gain, want) in [(3.0, base + 3), (100, 12), (-200, -96)] as [(Double, Float)] {
            let inserted = await session.insert(door, at: ids[0], gain: gain)
            let id = try XCTUnwrap(inserted, session.error ?? "")
            XCTAssertEqual(session.clips.first { $0.id == id }?.settings.gainDb, want)
        }
        let missing = await session.insert(door, at: -1)
        XCTAssertNil(missing)
        XCTAssertNotNil(session.error)
    }

    /// 缺素材时窗口里列出来；分轨导出先停下让用户决定，不先写文件。
    func testMissingSoundIsListedAndStemExportWaits() async throws {
        let tmp = try TempDir("aw-mix-missing")
        let (store, session, ids) = try await session(tmp)
        try FileManager.default.removeItem(at: TestSound.add(to: store, at: ids[0], name: "远处的雷声"))
        await session.reload()
        try await waitUntil("列出问题", timeout: 10) { !session.issues.isEmpty }
        XCTAssertEqual(session.issues.map(\.kind), [.missingSound])
        XCTAssertTrue(session.issues[0].message.contains("远处的雷声"))
        let out = tmp.url.appendingPathComponent("分轨")
        await session.export(to: out)
        XCTAssertEqual(session.pendingExport?.issues.count, 1)
        XCTAssertFalse(FileManager.default.fileExists(atPath: out.path))
        XCTAssertFalse(session.busy)
    }
}
