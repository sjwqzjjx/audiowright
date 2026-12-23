// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import CryptoKit
import XCTest
@testable import Audiowright

/// 下载前的空间检查、已装模型识别、网络重试、残留清理。不联网。
final class ReleaseStorageTests: XCTestCase, @unchecked Sendable {
    private let revision = String(repeating: "b", count: 40)
    private let repo = "mlx-community/test"
    private let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    private let whole = ReleaseDownload.Chunk(status: 200, range: nil, data: Data("abcdef".utf8))

    override func setUpWithError() throws {
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
    }

    override func tearDownWithError() throws { try FileManager.default.removeItem(at: root) }

    private var plan: ReleaseDownload {
        let hash = SHA256.hash(data: Data("abcdef".utf8)).map { String(format: "%02x", $0) }.joined()
        return ReleaseDownload(repository: repo, revision: revision,
                               files: ["config.json", "model.safetensors"].map { .init(path: $0, size: 6, sha256: hash) })
    }

    private var noFetch: @Sendable (URLRequest) async throws -> ReleaseDownload.Chunk {
        { _ in XCTFail("不应联网"); throw URLError(.badURL) }
    }

    private func assertFailure(contains text: String, _ body: () async throws -> Void) async {
        do {
            try await body()
            XCTFail("应当失败")
        } catch let error as ReleaseDownload.Failure {
            XCTAssertTrue(error.localizedDescription.contains(text), error.localizedDescription)
        } catch { XCTFail("错误类型不对：\(error)") }
    }

    func testStopsBeforeDownloadWhenSpaceIsShort() async throws {
        await assertFailure(contains: "磁盘空间不足") {
            try await plan.install(root: root, available: { _ in 11 }, fetch: noFetch)
        }
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: root.path), [])
        try await plan.install(root: root, available: { _ in 13 }, fetch: { [whole] _ in whole })
    }

    func testSpaceCheckCountsWhatIsAlreadyDownloaded() async throws {
        do {
            try await plan.install(root: root, fetch: { [whole] request in
                guard request.url?.lastPathComponent == "config.json" else { throw CancellationError() }
                return whole
            })
            XCTFail("应当中断")
        } catch is CancellationError {}
        XCTAssertNil(plan.missingSpace(root: root, available: 7))
        XCTAssertEqual(plan.missingSpace(root: root, available: 6), 1)
        XCTAssertNil(plan.missingSpace(root: root, available: nil))
    }

    func testRecognizesModelUnderHubAndHuggingFaceLinks() async throws {
        let fm = FileManager.default
        let folder = root.appendingPathComponent("hub/models--mlx-community--test")
        let snapshot = folder.appendingPathComponent("snapshots/\(revision)")
        let blobs = folder.appendingPathComponent("blobs")
        try fm.createDirectory(at: snapshot, withIntermediateDirectories: true)
        try fm.createDirectory(at: blobs, withIntermediateDirectories: true)
        try Data("abcdef".utf8).write(to: blobs.appendingPathComponent("blob"))
        for name in ["config.json", "model.safetensors"] {
            try fm.createSymbolicLink(atPath: snapshot.appendingPathComponent(name).path,
                                      withDestinationPath: "../../blobs/blob")
        }
        // 根目录选上一级或 hub 本身都认得，不联网也不另存一份。
        for choice in [root, root.appendingPathComponent("hub")] {
            let outcome = try await plan.install(root: choice, fetch: noFetch)
            XCTAssertEqual(outcome, .alreadyInstalled)
            XCTAssertNotNil(ReleaseStorage.snapshot(root: choice, repository: repo, revision: revision))
        }
        XCTAssertEqual(try fm.contentsOfDirectory(atPath: root.path), ["hub"])
    }

    func testNewModelJoinsExistingHubLayout() async throws {
        let hub = root.appendingPathComponent("hub")
        try FileManager.default.createDirectory(at: hub, withIntermediateDirectories: false)
        let outcome = try await plan.install(root: root, fetch: { [whole] _ in whole })
        XCTAssertEqual(outcome, .downloaded)
        XCTAssertTrue(FileManager.default.fileExists(
            atPath: hub.appendingPathComponent("models--mlx-community--test/snapshots/\(revision)/config.json").path))
    }

    func testRetriesTransientErrorsAndGivesUpClearly() async throws {
        let calls = Counter(), notices = Counter()
        try await plan.install(root: root, retrying: { _ in notices.next() }, pause: { _ in }, fetch: { [whole] _ in
            switch calls.next() {
            case 1: throw URLError(.networkConnectionLost)
            case 2: throw URLError(.timedOut)
            case 3: throw ReleaseDownload.Rejected(status: 503)
            default: return whole
            }
        })
        XCTAssertEqual(notices.value, 3)
        XCTAssertEqual(calls.value, 5)

        let other = root.appendingPathComponent("other"), attempts = Counter()
        await assertFailure(contains: "已自动重试 5 次") {
            try await plan.install(root: other, pause: { _ in }, fetch: { _ in attempts.next(); throw URLError(.timedOut) })
        }
        XCTAssertEqual(attempts.value, 6)
        // 404 之类重试没有意义，立即报错。
        let rejected = Counter()
        await assertFailure(contains: "HTTP 404") {
            try await plan.install(root: other, pause: { _ in }, fetch: { _ in
                rejected.next()
                throw ReleaseDownload.Rejected(status: 404)
            })
        }
        XCTAssertEqual(rejected.value, 1)
    }

    func testResiduesAreListedAndRemovedWithoutTouchingSnapshots() async throws {
        do {
            try await plan.install(root: root, fetch: { [whole] request in
                guard request.url?.lastPathComponent == "config.json" else { throw CancellationError() }
                return whole
            })
            XCTFail("应当中断")
        } catch is CancellationError {}
        let kept = root.appendingPathComponent("models--mlx-community--test/snapshots/old")
        try FileManager.default.createDirectory(at: kept, withIntermediateDirectories: true)
        let found = ReleaseStorage.residues(root: root)
        XCTAssertEqual(found.map(\.bytes), [6])

        // 另一处正在下载时持有锁，不能删。
        let repository = found[0].url.deletingLastPathComponent()
        let lock = open(repository.path, O_RDONLY)
        XCTAssertEqual(flock(lock, LOCK_EX | LOCK_NB), 0)
        XCTAssertEqual(try ReleaseStorage.clean(found), 0)
        close(lock)

        XCTAssertEqual(try ReleaseStorage.clean(found), 6)
        XCTAssertEqual(ReleaseStorage.residues(root: root), [])
        XCTAssertTrue(FileManager.default.fileExists(atPath: kept.path))
    }

    func testDisconnectedVolumeIsReportedInsteadOfWritingToStartupDisk() async {
        let gone = URL(fileURLWithPath: "/Volumes/aw-missing-\(UUID().uuidString)/models")
        await assertFailure(contains: "外置盘未连接") { try await plan.install(root: gone, fetch: noFetch) }
        XCTAssertFalse(FileManager.default.fileExists(atPath: gone.deletingLastPathComponent().path))
    }

    func testSecondDownloadOfSameModelIsRefused() async throws {
        let repository = root.appendingPathComponent("models--mlx-community--test")
        try FileManager.default.createDirectory(at: repository, withIntermediateDirectories: false)
        let lock = open(repository.path, O_RDONLY)
        defer { close(lock) }
        XCTAssertEqual(flock(lock, LOCK_EX | LOCK_NB), 0)
        await assertFailure(contains: "正在下载") { try await plan.install(root: root, fetch: noFetch) }
    }

    /// HF 缓存常常只下了部分文件。补缺的，不重下已有的，也不覆盖。
    func testMissingFilesAreFilledIntoExistingSnapshot() async throws {
        let hash = plan.files[0].sha256
        let job = ReleaseDownload(repository: repo, revision: revision, files: plan.files
            + [.init(path: "README.md", size: 6, sha256: hash), .init(path: "tokenizer/vocab.json", size: 6, sha256: hash)])
        let repository = root.appendingPathComponent("hub/models--mlx-community--test")
        let snapshot = repository.appendingPathComponent("snapshots/\(revision)")
        try FileManager.default.createDirectory(at: snapshot, withIntermediateDirectories: true)
        for name in ["config.json", "model.safetensors"] {
            try Data("abcdef".utf8).write(to: snapshot.appendingPathComponent(name))
        }
        // 链接还在、内容已被删掉，也算缺失。
        try FileManager.default.createSymbolicLink(atPath: snapshot.appendingPathComponent("README.md").path,
                                                   withDestinationPath: "../../blobs/gone")
        let names = Names()
        let outcome = try await job.install(root: root, progress: { done, total in
            XCTAssertEqual(total, 12, "进度只算要补下的部分")
            if names.all.isEmpty { XCTAssertEqual(done, 0, "校验已有文件不能先把进度走满") }
        }, available: { _ in 20 }, fetch: { [whole] request in
            names.add(request.url?.lastPathComponent ?? "")
            return whole
        })
        XCTAssertEqual(outcome, .downloaded)
        XCTAssertEqual(names.all.sorted(), ["README.md", "vocab.json"])
        XCTAssertEqual(try Data(contentsOf: snapshot.appendingPathComponent("README.md")), Data("abcdef".utf8))
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: repository.path), ["snapshots"], "暂存目录要清掉")
        let again = try await job.install(root: root, fetch: noFetch)
        XCTAssertEqual(again, .alreadyInstalled)
        // 已有文件损坏时不补也不改，照旧报错。
        try Data("broken".utf8).write(to: snapshot.appendingPathComponent("config.json"))
        try FileManager.default.removeItem(at: snapshot.appendingPathComponent("README.md"))
        await assertFailure(contains: "config.json") { try await job.install(root: root, fetch: noFetch) }
        XCTAssertEqual(try Data(contentsOf: snapshot.appendingPathComponent("config.json")), Data("broken".utf8))
    }

    /// 补缺期间别的工具也下好了同一个文件：保留它的，不覆盖。
    func testFillNeverOverwritesAFileThatAppearedMeanwhile() async throws {
        let snapshot = root.appendingPathComponent("models--mlx-community--test/snapshots/\(revision)")
        try FileManager.default.createDirectory(at: snapshot, withIntermediateDirectories: true)
        try Data("abcdef".utf8).write(to: snapshot.appendingPathComponent("config.json"))
        let target = snapshot.appendingPathComponent("model.safetensors")
        do {
            try await plan.install(root: root, fetch: { [whole] _ in
                try Data("theirs".utf8).write(to: target)
                return whole
            })
            XCTFail("目标已存在时不应报告成功")
        } catch {}
        XCTAssertEqual(try Data(contentsOf: target), Data("theirs".utf8))
    }

    func testVolumeUsesNearestExistingParent() {
        let volume = ReleaseStorage.volume(at: root.appendingPathComponent("not/yet/created"))
        XCTAssertTrue(volume.isStartup)
        XCTAssertGreaterThan(volume.available ?? 0, 0)
        XCTAssertFalse(volume.name.isEmpty)
    }
}

private final class Names: @unchecked Sendable {
    private let lock = NSLock()
    private var names: [String] = []
    var all: [String] { lock.withLock { names } }
    func add(_ name: String) { lock.withLock { names.append(name) } }
}

private final class Counter: @unchecked Sendable {
    private let lock = NSLock()
    private var count = 0
    var value: Int { lock.withLock { count } }
    @discardableResult func next() -> Int { lock.withLock { count += 1; return count } }
}
