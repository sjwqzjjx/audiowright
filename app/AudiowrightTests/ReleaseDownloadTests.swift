// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import CryptoKit
import XCTest
@testable import Audiowright

final class ReleaseDownloadTests: XCTestCase, @unchecked Sendable {
    private let revision = String(repeating: "a", count: 40)
    private let repo = "mlx-community/test"
    private let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)

    override func setUpWithError() throws {
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: false)
    }

    override func tearDownWithError() throws {
        try FileManager.default.removeItem(at: root)
    }

    private func plan(path: String = "model.safetensors") -> ReleaseDownload {
        let hash = SHA256.hash(data: Data("abcdef".utf8)).map { String(format: "%02x", $0) }.joined()
        return ReleaseDownload(repository: repo, revision: revision,
                               files: ["config.json", path].map { .init(path: $0, size: 6, sha256: hash) })
    }

    func testInterruptionResumesWithoutPublishingPartialSnapshot() async throws {
        let target = root.appendingPathComponent("models--mlx-community--test/snapshots/\(revision)")
        let job = plan()
        do {
            try await job.install(root: root, chunkSize: 3, fetch: { request in
                if request.value(forHTTPHeaderField: "Range") == "bytes=0-2" {
                    return .init(status: 206, range: "bytes 0-2/6", data: Data("abc".utf8))
                }
                throw CancellationError()
            })
            XCTFail("应该中断")
        } catch is CancellationError {}
        XCTAssertFalse(FileManager.default.fileExists(atPath: target.path))
        try await job.install(root: root, chunkSize: 3, fetch: { request in
            if request.url?.lastPathComponent == "config.json" {
                XCTAssertEqual(request.value(forHTTPHeaderField: "Range"), "bytes=3-5")
                return .init(status: 206, range: "bytes 3-5/6", data: Data("def".utf8))
            }
            // 镜像忽略 Range，完整响应必须从头写。
            return .init(status: 200, range: nil, data: Data("abcdef".utf8))
        })
        XCTAssertEqual(try Data(contentsOf: target.appendingPathComponent("config.json")), Data("abcdef".utf8))
        try await job.install(root: root, fetch: { _ in throw URLError(.badURL) })
    }

    func testRejectsBadDigestRangeSymlinkAndPath() async throws {
        for path in ["../model.safetensors", "/model.safetensors", "a//m.safetensors", "x%2fy.safetensors"] {
            XCTAssertThrowsError(try plan(path: path).validate(repository: repo))
        }
        XCTAssertThrowsError(try plan().validate(repository: "wrong/model"))
        for reply in [ReleaseDownload.Chunk(status: 206, range: "bytes 1-5/6", data: Data("abcdef".utf8)),
                      .init(status: 200, range: nil, data: Data("broken".utf8))] {
            do {
                try await plan().install(root: root, fetch: { _ in reply })
                XCTFail("无效响应不应发布")
            } catch is ReleaseDownload.Failure {}
        }
        let alias = root.appendingPathComponent("models--mlx-community--test")
        if FileManager.default.fileExists(atPath: alias.path) { try FileManager.default.removeItem(at: alias) }
        try FileManager.default.createSymbolicLink(at: alias, withDestinationURL: root)
        do {
            try await plan().install(root: root, fetch: { _ in throw URLError(.badURL) })
            XCTFail("不能跟随内部符号链接")
        } catch is ReleaseDownload.Failure {}
    }

    func testChangedManifestDoesNotPublishOldFilesOrOverwriteSnapshot() async throws {
        let target = root.appendingPathComponent("models--mlx-community--test/snapshots/\(revision)")
        let reply = ReleaseDownload.Chunk(status: 200, range: nil, data: Data("abcdef".utf8))
        do {
            try await plan(path: "old.safetensors").install(root: root, check: { _ in
                throw CancellationError()
            }, fetch: { _ in reply })
            XCTFail("发布前应中断")
        } catch is CancellationError {}
        try await plan().install(root: root, fetch: { _ in reply })
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: target.path).sorted(),
                       ["config.json", "model.safetensors"])
        let config = target.appendingPathComponent("config.json")
        try Data("broken".utf8).write(to: config)
        do {
            try await plan().install(root: root, fetch: { _ in reply })
            XCTFail("不能覆盖损坏的旧快照")
        } catch is ReleaseDownload.Failure {}
        XCTAssertEqual(try Data(contentsOf: config), Data("broken".utf8))
    }

    func testUpdateRequiresHTTPSAndPublicKey() {
        let key = Data(repeating: 1, count: 32).base64EncodedString()
        XCTAssertTrue(ReleaseUpdateConfig.valid(feed: "https://example.org/appcast.xml", key: key))
        XCTAssertFalse(ReleaseUpdateConfig.valid(feed: "http://example.org/appcast.xml", key: key))
        XCTAssertFalse(ReleaseUpdateConfig.valid(feed: "https:///appcast.xml", key: key))
        XCTAssertFalse(ReleaseUpdateConfig.valid(feed: "https://user:pwd@example.org/appcast.xml", key: key))
        for length in [31, 33] {
            let wrong = Data(repeating: 1, count: length).base64EncodedString()
            XCTAssertFalse(ReleaseUpdateConfig.valid(feed: "https://example.org/appcast.xml", key: wrong), "\(length) 字节")
        }
        XCTAssertFalse(ReleaseUpdateConfig.valid(feed: "https://example.org/appcast.xml", key: ""))
    }
}
