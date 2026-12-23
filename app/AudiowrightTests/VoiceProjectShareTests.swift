// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation
import XCTest
@testable import Audiowright

@MainActor
final class VoiceProjectShareTests: XCTestCase {
    private func voice(_ vault: VoiceVault, _ sample: UInt8, source: String = "旁白.wav") throws -> VoiceRecord {
        try vault.save(name: "../不作为文件名", language: "zh", source: source, original: Data([sample]),
                       pcm: Data(repeating: sample, count: 8_000), transcript: "你好",
                       consent: .authorized(owner: "作者", license: "用于朗读", proof: Data([1])))
    }

    func testShareOpensAndOnlyIncludesSelectedReferencedVoice() async throws {
        let tmp = try TempDir("aw-share")
        let source = try await tmp.createProject(TestBooks.small, structure: .volumes)
        let project = try Project.open(path: source.path)
        let dest = tmp.url.appendingPathComponent("分享")
        let vault = VoiceVault(root: tmp.url.appendingPathComponent("声音"))
        let book = try voice(vault, 1)
        let line = try voice(vault, 2)
        let other = try voice(vault, 3)
        _ = try project.setDefaultVoiceId(voiceId: book.id)
        let chapter = try XCTUnwrap(project.chapters().first)
        let segment = try XCTUnwrap(project.segments(chapterId: chapter.id, offset: 0, limit: 1).first)
        _ = try project.setSegmentVoiceOverride(segmentId: segment.id, voiceId: line.id)
        try project.setCastingConsentHost(host: "private.example")
        try project.setCloudSpendLimit(limitMicroYuan: 123456)
        let cache = source.appendingPathComponent("cache")
        try FileManager.default.createDirectory(at: cache, withIntermediateDirectories: true)
        try Data("私有缓存".utf8).write(to: cache.appendingPathComponent("草稿"))
        try FileManager.default.createSymbolicLink(at: source.appendingPathComponent("链接"), withDestinationURL: tmp.url)
        try await Task.detached {
            try VoiceProjectShare.export(project: project, source: source, destination: dest,
                                         selectedVoiceIDs: [line.id, other.id], vault: vault)
        }.value
        let files = try FileManager.default.contentsOfDirectory(at: dest, includingPropertiesForKeys: nil)
        XCTAssertEqual(files.count, 2)
        let archive = try XCTUnwrap(files.first { $0.pathExtension == "awvoice" })
        XCTAssertEqual(try vault.inspect(archive).id, line.id)
        let copyURL = try XCTUnwrap(files.first { $0.pathExtension == "awproj" })
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: copyURL.path), ["project.sqlite"])
        let bytes = try Data(contentsOf: copyURL.appendingPathComponent("project.sqlite"))
        XCTAssertNil(bytes.range(of: Data("private.example".utf8)))
        let copy = try Project.open(path: copyURL.path)
        XCTAssertEqual(try copy.summary().segmentCount, try project.summary().segmentCount)
        XCTAssertEqual(try copy.volumes().count, 2)
        XCTAssertEqual(try Set(copy.referencedVoiceIds()), [book.id, line.id])
        XCTAssertNil(try copy.castingConsentHost())
        XCTAssertNil(try copy.cloudSpend().limitMicroYuan)
        XCTAssertEqual(try project.castingConsentHost(), "private.example")
        XCTAssertEqual(try project.cloudSpend().limitMicroYuan, 123456)
    }

    func testNoOptInOmitsVoiceAndFailedShareNeverOverwritesOrPublishes() async throws {
        let tmp = try TempDir("aw-share")
        let source = try await tmp.createProject(TestBooks.small)
        let project = try Project.open(path: source.path)
        let vault = VoiceVault(root: tmp.url.appendingPathComponent("声音"))
        let record = try voice(vault, 1)
        _ = try project.setDefaultVoiceId(voiceId: record.id)
        let dest = tmp.url.appendingPathComponent("分享")
        let bad = tmp.url.appendingPathComponent("失败")
        let link = tmp.url.appendingPathComponent("链接")
        let sourceLink = tmp.url.appendingPathComponent("别名.awproj")
        try FileManager.default.createSymbolicLink(at: link, withDestinationURL: tmp.url)
        try FileManager.default.createSymbolicLink(at: sourceLink, withDestinationURL: source)
        try vault.revoke(record.id)
        try await Task.detached {
            try VoiceProjectShare.export(project: project, source: source, destination: dest,
                                         selectedVoiceIDs: [], vault: vault)
            XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: dest.path).count, 1)
            XCTAssertThrowsError(try VoiceProjectShare.export(project: project, source: source, destination: bad,
                                                               selectedVoiceIDs: [record.id], vault: vault))
            for (from, to) in [(source, dest), (sourceLink, bad), (source, link),
                               (source, link.appendingPathComponent("失败")), (source, source.appendingPathComponent("失败"))] {
                XCTAssertThrowsError(try VoiceProjectShare.export(project: project, source: from, destination: to,
                                                                  selectedVoiceIDs: [], vault: vault))
            }
        }.value
        XCTAssertFalse(FileManager.default.fileExists(atPath: bad.path))
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: dest.path).count, 1)
        XCTAssertFalse(try FileManager.default.contentsOfDirectory(atPath: tmp.url.path).contains { $0.hasPrefix(".") })
    }

    func testSelectedVoiceWithEmbeddedSourcePathIsNotPublished() async throws {
        let tmp = try TempDir("aw-share")
        let source = try await tmp.createProject(TestBooks.small)
        let project = try Project.open(path: source.path)
        let vault = VoiceVault(root: tmp.url.appendingPathComponent("声音"))
        for origin in ["/Users/someone/录音.wav", "导入自 /Users/someone/录音.wav", "https://private.example/speech"] {
            let record = try voice(vault, 4, source: origin)
            _ = try project.setDefaultVoiceId(voiceId: record.id)
            let dest = tmp.url.appendingPathComponent(UUID().uuidString)
            await Task.detached {
                do {
                    try VoiceProjectShare.export(project: project, source: source, destination: dest,
                                                 selectedVoiceIDs: [record.id], vault: vault)
                    XCTFail("声音来源含私有路径或接口时不应发布")
                } catch VoiceProjectShare.Failure.privateSource {
                    XCTAssertFalse(FileManager.default.fileExists(atPath: dest.path))
                } catch {
                    XCTFail("意外的失败：\(error)")
                }
            }.value
        }
    }

    /// 声音包已经写进暂存目录后才撤销：不能发布，也不留下暂存。
    func testVoiceRevokedWhileSharingIsNotPublished() async throws {
        let tmp = try TempDir("aw-share")
        let source = try await tmp.createProject(TestBooks.small)
        let project = try Project.open(path: source.path)
        let vault = VoiceVault(root: tmp.url.appendingPathComponent("声音"))
        let record = try voice(vault, 5)
        _ = try project.setDefaultVoiceId(voiceId: record.id)
        let dest = tmp.url.appendingPathComponent("分享")
        await Task.detached {
            do {
                try VoiceProjectShare.export(project: project, source: source, destination: dest,
                                             selectedVoiceIDs: [record.id], vault: vault,
                                             willPublish: { try vault.revoke(record.id) })
                XCTFail("撤销后不应发布")
            } catch VoiceVaultError.revoked {
            } catch { XCTFail("意外的失败：\(error)") }
        }.value
        XCTAssertFalse(FileManager.default.fileExists(atPath: dest.path))
        XCTAssertFalse(try FileManager.default.contentsOfDirectory(atPath: tmp.url.path).contains { $0.hasPrefix(".") })
    }
}
