// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AVFoundation
import CryptoKit
import XCTest
@testable import Audiowright

@MainActor
final class SoundLibraryTests: XCTestCase {
    private func project() throws -> URL {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        addTeardownBlock { try FileManager.default.removeItem(at: root) }
        return root
    }

    private func fixture(_ root: URL, rate: Double = 44100, channels: UInt32 = 2) throws -> URL {
        let url = root.appendingPathComponent("本机名字.wav")
        let format = try XCTUnwrap(AVAudioFormat(standardFormatWithSampleRate: rate, channels: channels))
        let file = try AVAudioFile(forWriting: url, settings: format.settings)
        let buffer = try XCTUnwrap(AVAudioPCMBuffer(pcmFormat: format, frameCapacity: UInt32(rate)))
        buffer.frameLength = buffer.frameCapacity
        for c in 0..<Int(channels) {
            for i in 0..<Int(rate) {
                let hz = c == 0 ? 440.0 : 880.0
                buffer.floatChannelData![c][i] = Float(sin(2 * .pi * hz * Double(i) / rate) / 2)
            }
        }
        try file.write(from: buffer)
        return url
    }

    func testSharedAssetCopyKeepsIndependentOriginalAndLicense() async throws {
        let source = try project(), book = try project()
        let library = SoundLibrary.shared
        let saved = try await library.importFile(projectURL: source, fileURL: fixture(source), name: "雨声",
                                                 kind: "ambience", tags: ["雨"], license: "自用", shareable: false)
        let copy = try await library.copyAsset(saved, from: source, to: book)
        let again = try await library.copyAsset(saved, from: source, to: book)
        XCTAssertEqual(copy.id, again.id)
        try await library.remove(saved, projectURL: source)
        let result = try await library.verified(copy, projectURL: book)
        XCTAssertEqual(result.fingerprint, saved.fingerprint)
        XCTAssertEqual(result.license, saved.license)
        XCTAssertEqual(result.originalHash, saved.originalHash)
        XCTAssertNil(result.originalProblem)
        XCTAssertFalse(result.shareable)
    }

    func testOriginalsReopenAndReconnectVerifyBothFingerprints() async throws {
        let root = try project()
        let file = try fixture(root)
        let library = SoundLibrary.shared
        let asset = try await library.importFile(projectURL: root, fileURL: file, name: "门", kind: "sfx",
                                                 tags: ["敲门"], license: "自用", shareable: false)
        XCTAssertEqual(asset.originalRate, 44100)
        XCTAssertEqual(asset.originalChannels, 2)
        XCTAssertEqual(asset.frames, 48000)
        let raw = asset.rawURL(in: root)
        let bytes = try Data(contentsOf: raw)
        XCTAssertEqual(bytes.count, 48000 * 8)
        XCTAssertEqual(asset.fingerprint, SHA256.hash(data: bytes).map { String(format: "%02x", $0) }.joined())
        bytes.withUnsafeBytes { data in
            let samples = data.bindMemory(to: Float.self)
            for ch in 0..<2 {
                let crossings = (1..<48000).filter { i in
                    samples[2 * (i - 1) + ch] <= 0 && samples[2 * i + ch] > 0
                }
                XCTAssertEqual(Double(crossings.count), Double((ch + 1) * 440), accuracy: 2)
            }
        }
        let backup = try Data(contentsOf: file)
        try FileManager.default.removeItem(at: file)
        let reopened = try await library.load(projectURL: root)
        XCTAssertTrue(reopened.contains { $0.id == asset.id && $0.isUsable && $0.matches("敲门") })
        try Data(repeating: 0, count: bytes.count).write(to: raw)
        let broken = try await library.refresh(projectURL: root)
        XCTAssertFalse(try XCTUnwrap(broken.first { $0.id == asset.id }).isUsable)
        _ = try await library.restore(asset, projectURL: root)
        XCTAssertEqual(try Data(contentsOf: raw), bytes)
        try FileManager.default.removeItem(at: raw)
        let wrong = try fixture(root, rate: 32000, channels: 1)
        do {
            _ = try await library.relink(asset, projectURL: root, fileURL: wrong)
            XCTFail("错误原件不能重连")
        } catch {}
        try backup.write(to: file)
        _ = try await library.relink(asset, projectURL: root, fileURL: file)
        XCTAssertEqual(try Data(contentsOf: raw), bytes)
    }

    func testBuiltinsAndGeneratedMetadata() async throws {
        let root = try project()
        let library = SoundLibrary.shared
        let assets = try await library.load(projectURL: root)
        XCTAssertEqual(Set(assets.map(\.kind)), ["sfx", "ambience", "music"])
        for tag in ["雨", "开门", "脚步", "敲门", "紧张"] {
            XCTAssertTrue(assets.contains { $0.matches(tag) && $0.isUsable && $0.license.contains("CC0") })
        }
        let file = try fixture(root, rate: 24000, channels: 1)
        let generated = try await library.addGenerated(projectURL: root, fileURL: file, name: "电铃", kind: "sfx",
            prompt: "门铃声", modelVersion: "本机 v2", parameters: ["步数": "8"], seed: 27, license: "自用")
        let list = try await library.refresh(projectURL: root)
        let saved = try XCTUnwrap(list.first { $0.id == generated.id })
        XCTAssertEqual(saved.generation?.seed, 27)
        XCTAssertEqual(saved.generation?.parameters["步数"], "8")
        XCTAssertEqual(saved.frames, 48000)
        let data = try Data(contentsOf: saved.rawURL(in: root))
        data.withUnsafeBytes { raw in
            let samples = raw.bindMemory(to: Float.self)
            XCTAssertTrue((0..<48000).allSatisfy { samples[2 * $0] == samples[2 * $0 + 1] })
        }
    }

    func testShareOnlyCopiesLicensedSelectedReferencesAndRejectsCorruption() async throws {
        let root = try project(), copy = try project()
        let file = try fixture(root)
        let library = SoundLibrary.shared
        let sounds = try await library.load(projectURL: root)
        let unused = try XCTUnwrap(sounds.first)
        let asset = try await library.importFile(projectURL: root, fileURL: file, name: "钟", kind: "sfx",
                                                tags: ["钟响"], license: "允许分发", shareable: true)
        let disallowed = try await library.importFile(projectURL: root, fileURL: file, name: "私有", kind: "music",
                                                     tags: [], license: "自用", shareable: false)
        let refs = [SoundReference(asset), SoundReference(disallowed)]
        XCTAssertThrowsError(try SoundShare.copy(from: root, to: copy, selected: [disallowed.id], references: refs))
        try SoundShare.copy(from: root, to: copy, selected: [asset.id, unused.id], references: refs)
        let index = try Data(contentsOf: copy.appendingPathComponent("sounds/index.json"))
        let text = String(decoding: index, as: UTF8.self)
        XCTAssertFalse(text.contains("本机名字"))
        XCTAssertFalse(text.contains(root.path))
        XCTAssertFalse(text.contains(unused.id))
        XCTAssertFalse(text.contains(disallowed.id))
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: copy.appendingPathComponent("sounds").path).sorted(),
                       [asset.fingerprint + ".f32", "index.json"].sorted())
        let reopened = try await library.load(projectURL: copy)
        XCTAssertTrue(reopened.contains { $0.id == asset.id && $0.isUsable })
        try Data([0]).write(to: asset.rawURL(in: root))
        let bad = try project()
        XCTAssertThrowsError(try SoundShare.copy(from: root, to: bad, selected: [asset.id], references: refs))
    }

    func testPreviewUsesArchivedStereoAndMissingReferenceChecksBeforePublishing() async throws {
        let root = try project(), receiver = try project()
        let file = try fixture(root)
        let library = SoundLibrary.shared
        let source = try await library.importFile(projectURL: root, fileURL: file, name: "琴声", kind: "music",
                                                  tags: [], license: "原创", shareable: false)
        let reference = SoundReference(source)
        let preview = try SoundAudio.preview(source, project: root)
        defer { try? FileManager.default.removeItem(at: preview) }
        let wav = try AVAudioFile(forReading: preview)
        XCTAssertEqual(wav.length, source.frames)
        XCTAssertEqual(wav.fileFormat.sampleRate, 48000)
        XCTAssertEqual(wav.fileFormat.channelCount, 2)
        let wrong = try fixture(receiver, rate: 24000, channels: 1)
        do {
            _ = try await library.importFile(projectURL: receiver, fileURL: wrong, name: "琴声", kind: "music",
                                             tags: [], license: "自用", shareable: false, matching: reference)
            XCTFail("不匹配的音频不得入库")
        } catch SoundError.mismatch {}
        XCTAssertTrue(try SoundFiles.index(SoundFiles.folder(receiver)).isEmpty)
        let repaired = try await library.importFile(projectURL: receiver, fileURL: file, name: "琴声", kind: "music",
                                                     tags: [], license: "自用", shareable: false, matching: reference)
        XCTAssertEqual(SoundReference(repaired), reference)
        let original = root.appendingPathComponent("sounds/\(try XCTUnwrap(source.originalHash)).original")
        try Data([0]).write(to: original)
        // 混音音频完好，原件坏了只提示，不影响使用。
        _ = try await library.verified(source, projectURL: root)
        let listed = try await library.refresh(projectURL: root)
        let noted = try XCTUnwrap(listed.first { $0.id == source.id })
        XCTAssertTrue(noted.isUsable)
        XCTAssertNotNil(noted.originalProblem)
        _ = try await library.relink(source, projectURL: root, fileURL: file)
        _ = try await library.verified(source, projectURL: root)
    }

    func testSymlinkAndNonFiniteRawCannotEnterTheLibrary() async throws {
        let root = try project()
        let file = root.appendingPathComponent("错误.f32")
        try [Float.nan, 0].withUnsafeBytes { try Data($0).write(to: file) }
        do {
            _ = try await SoundLibrary.shared.importFile(projectURL: root, fileURL: file, name: "无效", kind: "music",
                                                          tags: [], license: "自用", shareable: false)
            XCTFail("非法样本不能入库")
        } catch SoundError.format {}
        let redirected = try project()
        try FileManager.default.createSymbolicLink(at: redirected.appendingPathComponent("sounds"), withDestinationURL: root)
        do {
            _ = try await SoundLibrary.shared.load(projectURL: redirected)
            XCTFail("素材库不能通过链接写入其他目录")
        } catch SoundError.invalid {}
    }
}

extension SoundLibraryTests {
    func testEditableLicenseWithURLCanBeSharedAndLocalPathsCannot() async throws {
        let root = try project(), copy = try project()
        let file = try fixture(root)
        let library = SoundLibrary.shared
        let license = "CC BY 4.0 https://creativecommons.org/licenses/by/4.0/"
        let asset = try await library.importFile(projectURL: root, fileURL: file, name: "钟", kind: "sfx",
                                                 tags: ["室内/钟响"], license: license, credit: "作者 / example.org",
                                                 shareable: true)
        try SoundShare.copy(from: root, to: copy, selected: [asset.id], references: [SoundReference(asset)])
        let shared = try XCTUnwrap(SoundFiles.index(SoundFiles.folder(copy)).first)
        XCTAssertEqual(shared.license, license)
        XCTAssertEqual(shared.credit, "作者 / example.org")
        XCTAssertEqual(shared.tags, ["室内/钟响"])
        let edited = try await library.update(asset, projectURL: root, name: "座钟", tags: ["钟"], license: "自用",
                                              credit: " ", shareable: false)
        let list = try await library.refresh(projectURL: root)
        XCTAssertEqual(list.first { $0.id == asset.id }?.name, "座钟")
        XCTAssertNil(edited.credit)
        XCTAssertEqual(SoundReference(edited), SoundReference(asset))
        for bad in ["见 /" + "Users/某人/授权.txt", "file:///tmp/a", "~/许可.txt", "C:\\许可.txt"] {
            do {
                _ = try await library.update(edited, projectURL: root, name: "座钟", tags: [], license: bad,
                                             credit: "", shareable: true)
                XCTFail("本机路径不能写进说明：\(bad)")
            } catch SoundError.localPath {}
        }
    }

    func testDuplicateImportRemovalAndBuiltinsAreProtected() async throws {
        let root = try project()
        let file = try fixture(root)
        let library = SoundLibrary.shared
        let asset = try await library.importFile(projectURL: root, fileURL: file, name: "钟", kind: "sfx",
                                                 tags: [], license: "自用", shareable: false)
        do {
            _ = try await library.importFile(projectURL: root, fileURL: file, name: "钟二", kind: "sfx",
                                             tags: [], license: "自用", shareable: false)
            XCTFail("重复导入应有提示")
        } catch SoundError.duplicate(let name) { XCTAssertEqual(name, "钟") }
        let music = try await library.importFile(projectURL: root, fileURL: file, name: "同一段", kind: "music",
                                                 tags: [], license: "自用", shareable: false)
        try await library.remove(asset, projectURL: root)
        XCTAssertTrue(FileManager.default.fileExists(atPath: music.rawURL(in: root).path), "另一条素材还在用这段音频")
        try await library.remove(music, projectURL: root)
        XCTAssertFalse(FileManager.default.fileExists(atPath: music.rawURL(in: root).path))
        let list = try await library.load(projectURL: root)
        XCTAssertFalse(list.contains { [asset.id, music.id].contains($0.id) })
        let builtin = try XCTUnwrap(list.first)
        do { try await library.remove(builtin, projectURL: root); XCTFail("内置素材不能删") } catch SoundError.builtin {}
    }

    func testRawReconnectNeedsNoOriginalAndBuiltinsAreRestored() async throws {
        let root = try project()
        let file = try fixture(root)
        let library = SoundLibrary.shared
        let asset = try await library.importFile(projectURL: root, fileURL: file, name: "钟", kind: "sfx",
                                                 tags: [], license: "自用", shareable: false)
        let raw = root.appendingPathComponent("备份.f32")
        try FileManager.default.moveItem(at: asset.rawURL(in: root), to: raw)
        try FileManager.default.removeItem(at: root.appendingPathComponent("sounds/\(try XCTUnwrap(asset.originalHash)).original"))
        _ = try await library.relink(asset, projectURL: root, fileURL: raw)
        _ = try await library.verified(asset, projectURL: root)

        let donor = try await library.load(projectURL: root)
        let builtins = donor.filter { SoundPreset.isBuiltin($0.id) }
        let empty = try project()
        let restored = try await library.restoreBuiltins(projectURL: empty, references: Set(builtins.map(SoundReference.init)))
        XCTAssertEqual(restored, builtins.count)
        for asset in builtins { _ = try await library.verified(asset, projectURL: empty) }
        let again = try await library.restoreBuiltins(projectURL: empty, references: Set(builtins.map(SoundReference.init)))
        XCTAssertEqual(again, 0)
    }
}

extension SoundLibraryTests {
    func testLocalPathsNextToChineseTextAreCaughtAndLinksPass() {
        let user = "/" + "Users/某人/a.wav", disk = "/" + "Volumes/盘/y"
        for bad in ["来自\(user)", "作者；\(disk)", "见C:\\a.txt", "见c:/资料/a.txt", "原件~/音效/a.wav", "（\(user)）",
                    "备份在/home/me/a.wav", "/tmp/某人.wav", "放在/" + "Users/某人", "见\\\\nas\\共享"] {
            XCTAssertFalse(SoundFiles.isPublic([bad]), bad)
        }
        for good in ["https://example.org/home/a/b.wav", "来自https://example.org/Users/a/b", "和/或", "室内/钟响/远处",
                     "CC BY 4.0（https://creativecommons.org/licenses/by/4.0/）", "作者:张三/李四", "http://example.org:8080/tmp/a/",
                     "https://example.org/~zhang/a/", "约 3/4/5 秒", "CC0"] {
            XCTAssertTrue(SoundFiles.isPublic([good]), good)
        }
    }

    /// 内置素材坏了用应用里的原件，不挡分享；用户自己的素材坏了指名道姓。
    func testDamagedSoundsDoNotBlockSharing() async throws {
        let root = try project(), copy = try project(), second = try project()
        let library = SoundLibrary.shared
        let sounds = try await library.load(projectURL: root)
        let rain = try XCTUnwrap(sounds.first { SoundPreset.isBuiltin($0.id) })
        let bell = try await library.importFile(projectURL: root, fileURL: fixture(root), name: "钟", kind: "sfx",
                                                tags: [], license: "允许分发", shareable: true)
        let original = try Data(contentsOf: rain.rawURL(in: root))
        for asset in [rain, bell] { try Data([0]).write(to: asset.rawURL(in: root)) }
        let refs = [SoundReference(rain), SoundReference(bell)]
        XCTAssertEqual(try SoundShare.damaged(in: root, references: refs), ["钟"])
        try SoundShare.copy(from: root, to: copy, selected: [], references: refs)
        XCTAssertEqual(try Data(contentsOf: rain.rawURL(in: copy)), original)
        do {
            try SoundShare.copy(from: root, to: second, selected: [bell.id], references: refs)
            XCTFail("坏的素材不能带走")
        } catch SoundError.damaged(let name) { XCTAssertEqual(name, "钟") }
        // 应用里已经没有同一版原件的内置素材：列出来，其余照常带走。
        let folder = try SoundFiles.folder(root)
        let bytes = Data(repeating: 1, count: 16), hash = SoundFiles.hex(SHA256.hash(data: bytes))
        let old = SoundAsset(id: rain.id, name: rain.name, kind: rain.kind, frames: 2, fingerprint: hash, tags: [],
                             originalRate: 48000, originalChannels: 2, source: rain.source, license: rain.license,
                             shareable: true)
        let saved = try SoundFiles.index(folder)
        try SoundFiles.save([old], in: folder)
        XCTAssertEqual(try SoundShare.damaged(in: root, references: [SoundReference(old)]), [old.name])
        XCTAssertEqual(try SoundShare.copy(from: root, to: project(), selected: [], references: [SoundReference(old)]), 0)
        try SoundFiles.save(saved, in: folder)
        // 重新打开工程时也会修好内置素材。
        _ = try await library.restoreBuiltins(projectURL: root, references: Set(refs))
        XCTAssertEqual(try Data(contentsOf: rain.rawURL(in: root)), original)
    }
}
