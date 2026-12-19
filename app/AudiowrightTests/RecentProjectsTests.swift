// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import XCTest
@testable import Audiowright

@MainActor
final class RecentProjectsTests: XCTestCase {
    private var dir: URL!

    override func setUp() async throws {
        dir = FileManager.default.temporaryDirectory.appendingPathComponent("aw-recent-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }

    override func tearDown() async throws {
        try? FileManager.default.removeItem(at: dir)
    }

    private var file: URL { dir.appendingPathComponent("recent.json") }

    private func makeProject(_ name: String) throws -> URL {
        let url = dir.appendingPathComponent("\(name).awproj", isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    private func summary(_ url: URL, title: String) -> ProjectSummary {
        ProjectSummary(path: url.path, title: title, author: "作者", language: "zh", structure: .flat,
                       volumeCount: 0, chapterCount: 3, segmentCount: 30, charCount: 1200)
    }

    func testRecordPersistsAndDedupes() throws {
        let url = try makeProject("甲")
        let store = RecentProjectsStore(fileURL: file)
        store.record(summary: summary(url, title: "甲"), at: url, now: Date(timeIntervalSince1970: 100))
        store.record(summary: summary(url, title: "甲"), at: url, now: Date(timeIntervalSince1970: 200))
        XCTAssertEqual(store.items.count, 1)
        let again = RecentProjectsStore(fileURL: file)
        XCTAssertEqual(again.items.count, 1)
        XCTAssertEqual(again.items[0].title, "甲")
        XCTAssertEqual(again.items[0].lastOpened, Date(timeIntervalSince1970: 200))
        XCTAssertEqual(again.items[0].chapterCount, 3)
    }

    func testRemove() throws {
        let url = try makeProject("乙")
        let store = RecentProjectsStore(fileURL: file)
        store.record(summary: summary(url, title: "乙"), at: url)
        store.remove(id: store.items[0].id)
        XCTAssertTrue(store.items.isEmpty)
        XCTAssertTrue(RecentProjectsStore(fileURL: file).items.isEmpty)
    }

    func testOrderNewestFirst() throws {
        let a = try makeProject("旧"), b = try makeProject("新")
        let store = RecentProjectsStore(fileURL: file)
        store.record(summary: summary(a, title: "旧"), at: a, now: Date(timeIntervalSince1970: 100))
        store.record(summary: summary(b, title: "新"), at: b, now: Date(timeIntervalSince1970: 300))
        XCTAssertEqual(store.items.map(\.title), ["新", "旧"])
        store.record(summary: summary(a, title: "旧"), at: a, now: Date(timeIntervalSince1970: 400))
        XCTAssertEqual(store.items.map(\.title), ["旧", "新"])
    }

    func testMissingProjectIsMarkedMissing() throws {
        let url = try makeProject("丙")
        let store = RecentProjectsStore(fileURL: file)
        store.record(summary: summary(url, title: "丙"), at: url)
        try FileManager.default.removeItem(at: url)
        XCTAssertTrue(store.isMissing(store.items[0]))
        XCTAssertNil(store.resolve(store.items[0]))
    }

    func testBookmarkFollowsRename() throws {
        let url = try makeProject("丁")
        let store = RecentProjectsStore(fileURL: file)
        store.record(summary: summary(url, title: "丁"), at: url)
        let moved = dir.appendingPathComponent("丁-改名.awproj")
        try FileManager.default.moveItem(at: url, to: moved)
        let resolved = try XCTUnwrap(store.resolve(store.items[0]))
        XCTAssertEqual(resolved.standardizedFileURL.resolvingSymlinksInPath().path,
                       moved.standardizedFileURL.resolvingSymlinksInPath().path)
        XCTAssertFalse(store.isMissing(store.items[0]))
    }

    func testUpdateProgress() throws {
        let url = try makeProject("戊")
        let store = RecentProjectsStore(fileURL: file)
        store.record(summary: summary(url, title: "戊"), at: url)
        store.update(id: store.items[0].id, progress: 0.5, lastChapterTitle: "第二章")
        let again = RecentProjectsStore(fileURL: file)
        XCTAssertEqual(again.items[0].progress, 0.5)
        XCTAssertEqual(again.items[0].lastChapterTitle, "第二章")
    }
}
