// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import XCTest
@testable import Audiowright

/// 下载前的选目录与确认、切换页面不中断、安装包内的许可文件。不联网。
@MainActor
final class ReleaseDownloadStoreTests: XCTestCase {
    private var tmp: TempDir!

    override func setUp() async throws { tmp = try TempDir("aw-download-store") }
    override func tearDown() async throws { tmp = nil }

    private func make(startup: Bool = false, available: Int64? = 100_000_000_000,
                      install: @escaping ReleaseDownloadStore.Install = { _, _, _, _, _, _ in .downloaded }) -> ReleaseDownloadStore {
        let store = ReleaseDownloadStore(
            volume: { _ in .init(name: "测试盘", available: available, isStartup: startup) }, install: install)
        store.loadBundled()
        return store
    }

    func testWithoutChosenFolderAsksFirstAndNeverDownloadsByDefault() async {
        let started = expectation(description: "不应开始")
        started.isInverted = true
        let store = make(install: { _, _, _, _, _, _ in started.fulfill(); return .downloaded })
        var asked = 0
        await store.prepare(root: tmp.url.appendingPathComponent("默认"), hasChosenRoot: false) { asked += 1; return nil }
        XCTAssertEqual(asked, 1)
        XCTAssertNil(store.request)
        XCTAssertFalse(store.isRunning)
        XCTAssertTrue(store.message.contains("没有下载"))
        await fulfillment(of: [started], timeout: 0.2)
    }

    func testChosenFolderIsConfirmedWithSizeAndVolumeThenSaved() async throws {
        let store = make(startup: true)
        let size = ReleaseDownloadStore.size(try XCTUnwrap(store.plan).total)
        let picked = tmp.url
        await store.prepare(root: URL(fileURLWithPath: "/默认"), hasChosenRoot: false) { picked }
        let request = try XCTUnwrap(store.request)
        XCTAssertTrue(request.text.contains(size) && request.text.contains("启动磁盘“测试盘”"), request.text)
        XCTAssertTrue(request.warnsStartupDisk)
        XCTAssertFalse(store.isRunning)
        XCTAssertEqual(store.confirm(), picked)
        await store.waitUntilIdle()
        XCTAssertEqual(store.completed, 1)

        // 已选过目录时不再弹选择，也不改设置。
        await store.prepare(root: picked, hasChosenRoot: true) { XCTFail("不应再选"); return nil }
        XCTAssertNotNil(store.request)
        XCTAssertNil(store.confirm())
        await store.waitUntilIdle()
    }

    func testLowSpaceStopsBeforeConfirmation() async {
        let store = make(available: 1_000)
        await store.prepare(root: tmp.url, hasChosenRoot: true) { nil }
        XCTAssertNil(store.request)
        XCTAssertTrue(store.message.contains("空间不足"), store.message)
    }

    func testReopeningPageKeepsDownloadRunning() async throws {
        let (gate, open) = AsyncStream<Void>.makeStream()
        let store = make(install: { _, _, _, _, progress, _ in
            progress(0.5)
            for await _ in gate { break }
            try Task.checkCancellation()
            return .downloaded
        })
        await store.prepare(root: tmp.url, hasChosenRoot: true) { nil }
        _ = store.confirm()
        // 页面消失再出现时只会调用这些；都不能打断正在进行的下载。
        store.loadBundled()
        store.refresh(root: tmp.url)
        store.cancelRequest()
        XCTAssertTrue(store.isRunning)
        XCTAssertNotNil(store.plan)
        open.yield()
        await store.waitUntilIdle()
        XCTAssertFalse(store.isRunning)
        XCTAssertEqual(store.completed, 1)
    }

    // MARK: - 状态与推理端一致

    /// 等后台读盘的结果，最多 5 秒。
    private func wait(_ text: String, line: UInt = #line, until done: () -> Bool) async throws {
        for _ in 0..<250 where !done() { try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertTrue(done(), text, line: line)
    }

    /// 在 root 里放一份推理端认得的语音检测模型，选中它。
    private func installDetector(_ store: ReleaseDownloadStore) throws -> URL {
        store.selected = try XCTUnwrap(ReleaseModelChoice.all.first { $0.rawValue == "silero-vad" })
        store.loadBundled()
        let repo = tmp.url.appendingPathComponent("models--mlx-community--silero-vad")
        let snapshot = repo.appendingPathComponent("snapshots/\(try XCTUnwrap(store.plan).revision)")
        try FileManager.default.createDirectory(at: snapshot, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: repo.appendingPathComponent("blobs"), withIntermediateDirectories: true)
        for file in try XCTUnwrap(store.plan).files {
            try Data("{}".utf8).write(to: snapshot.appendingPathComponent(file.path))
        }
        return repo
    }

    private func leftover(_ url: URL, age: TimeInterval) throws {
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("half".utf8).write(to: url)
        try FileManager.default.setAttributes([.modificationDate: Date(timeIntervalSinceNow: -age)], ofItemAtPath: url.path)
    }

    func testInterruptedCacheIsNotShownAsInstalledAndCanBeRepaired() async throws {
        let store = make(install: { _, _, _, _, _, _ in .alreadyInstalled })
        let repo = try installDetector(store)
        let old = repo.appendingPathComponent("blobs/abc.incomplete"), fresh = repo.appendingPathComponent("blobs/def.incomplete")
        try leftover(old, age: 3600)
        try leftover(fresh, age: 0)
        // 其他仓库没下完的文件与本 App 无关，不能列出，更不能删。
        let foreign = tmp.url.appendingPathComponent("models--someone--else/blobs/x.incomplete")
        try leftover(foreign, age: 3600)
        store.refresh(root: tmp.url)
        try await wait("要列出没下完的文件") { store.residues.count == 2 }
        XCTAssertFalse(store.installed, "推理端认不出，不能显示已安装")

        // 校验通过但推理端不认，要说清原因和出路，不能只说“校验通过”。
        await store.prepare(root: tmp.url, hasChosenRoot: true) { nil }
        await store.waitUntilIdle()
        XCTAssertTrue(store.message.contains("清理"), store.message)

        // 刚写过的可能正在下载，不删，并告诉用户。
        var reloads = 0
        store.onInstalled = { reloads += 1 }
        await store.cleanResidues(root: tmp.url)
        XCTAssertFalse(FileManager.default.fileExists(atPath: old.path))
        XCTAssertTrue(FileManager.default.fileExists(atPath: fresh.path))
        XCTAssertTrue(store.message.contains("没有清理"), store.message)

        try leftover(fresh, age: 3600)
        await store.cleanResidues(root: tmp.url)
        XCTAssertTrue(FileManager.default.fileExists(atPath: foreign.path))
        XCTAssertEqual(reloads, 2, "清理后要让 App 重读模型目录")
        try await wait("清理后应认得") { store.installed && store.residues.isEmpty }
    }

    func testEmptySnapshotIsNotInstalled() async throws {
        let store = make()
        let repo = try installDetector(store)
        let snapshots = repo.appendingPathComponent("snapshots")
        store.refresh(root: tmp.url)
        try await wait("完整时应认得") { store.installed }
        try FileManager.default.removeItem(at: snapshots)
        try FileManager.default.createDirectory(at: snapshots.appendingPathComponent("empty"), withIntermediateDirectories: true)
        store.refresh(root: tmp.url)
        try await wait("空快照不算已安装") { !store.installed }
    }

    func testMissingFilesAreExplainedBeforeFilling() async throws {
        let store = make()
        let repo = try installDetector(store)
        let plan = try XCTUnwrap(store.plan)
        try FileManager.default.removeItem(at: repo.appendingPathComponent("snapshots/\(plan.revision)/config.json"))
        await store.prepare(root: tmp.url, hasChosenRoot: true) { nil }
        let request = try XCTUnwrap(store.request)
        XCTAssertTrue(request.text.contains("缺 1 个文件"), request.text)
        XCTAssertTrue(request.text.contains(ReleaseDownloadStore.size(549)), request.text)
        store.cancelRequest()
    }

    func testDisconnectedVolumeIsReportedBeforeConfirmation() async {
        let store = make(startup: true)
        let gone = URL(fileURLWithPath: "/Volumes/aw-missing-\(UUID().uuidString)/models")
        await store.prepare(root: gone, hasChosenRoot: true) { nil }
        XCTAssertNil(store.request)
        XCTAssertTrue(store.message.contains("外置盘未连接"), store.message)
    }

    func testSuccessTellsAppAndCleaningWaitsForDownload() async throws {
        let (gate, open) = AsyncStream<Void>.makeStream()
        let store = make(install: { _, _, _, _, _, _ in
            for await _ in gate { break }
            return .downloaded
        })
        let partial = tmp.url.appendingPathComponent("models--a--b/\(ReleaseStorage.partialPrefix)x/data")
        try leftover(partial, age: 0)
        store.refresh(root: tmp.url)
        try await wait("要列出残留") { store.residues.count == 1 }
        var reloads = 0
        store.onInstalled = { reloads += 1 }
        await store.prepare(root: tmp.url, hasChosenRoot: true) { nil }
        _ = store.confirm()
        await store.cleanResidues(root: tmp.url)
        XCTAssertTrue(FileManager.default.fileExists(atPath: partial.path), "下载进行中不能清理")
        XCTAssertEqual(reloads, 0)
        open.yield()
        await store.waitUntilIdle()
        XCTAssertEqual(reloads, 1)
        await store.cleanResidues(root: tmp.url)
        XCTAssertFalse(FileManager.default.fileExists(atPath: partial.path))
    }

    /// 下载中改了模型目录：结束后列出的、清理的都只能是新目录里的。
    func testResiduesFollowCurrentFolder() async throws {
        let (gate, open) = AsyncStream<Void>.makeStream()
        let store = make(install: { _, _, _, _, _, _ in
            for await _ in gate { break }
            throw CancellationError()
        })
        let first = tmp.url.appendingPathComponent("旧"), second = tmp.url.appendingPathComponent("新")
        let kept = first.appendingPathComponent("models--a--b/\(ReleaseStorage.partialPrefix)x/data")
        let removed = second.appendingPathComponent("models--a--b/\(ReleaseStorage.partialPrefix)y/data")
        try leftover(kept, age: 0)
        try leftover(removed, age: 0)
        await store.prepare(root: first, hasChosenRoot: true) { nil }
        _ = store.confirm()
        store.refresh(root: second)
        open.yield()
        await store.waitUntilIdle()
        try await Task.sleep(for: .milliseconds(300))
        XCTAssertEqual(store.residues.map(\.url.lastPathComponent), [ReleaseStorage.partialPrefix + "y"])
        // 就算列表里还留着旧目录的，也不能删。
        store.refresh(root: first)
        try await wait("换回旧目录") { store.residues.map(\.url.lastPathComponent) == [ReleaseStorage.partialPrefix + "x"] }
        await store.cleanResidues(root: second)
        XCTAssertTrue(FileManager.default.fileExists(atPath: kept.path))
    }

    func testBundleContainsLegalTexts() throws {
        for (name, ext) in [("LICENSE", nil), ("NOTICE", nil), ("ThirdPartyNotices", "txt")] as [(String, String?)] {
            let url = try XCTUnwrap(Bundle.main.url(forResource: name, withExtension: ext), name)
            XCTAssertGreaterThan(try Data(contentsOf: url).count, 100)
        }
        let notices = try String(contentsOf: XCTUnwrap(Bundle.main.url(forResource: "ThirdPartyNotices", withExtension: "txt")),
                                 encoding: .utf8)
        for name in ["uniffi 0.33.0", "mlx-swift 0.33.0", "mlx-audio-swift v0.2.2", "silero-vad", "Mozilla Public License"] {
            XCTAssertTrue(notices.contains(name), name)
        }
    }
}
