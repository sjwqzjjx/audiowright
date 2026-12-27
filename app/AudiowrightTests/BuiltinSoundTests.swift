// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AVFoundation
import CryptoKit
import XCTest
@testable import Audiowright

@MainActor
final class BuiltinSoundTests: XCTestCase {
    private var tmp: TempDir!
    private var defaults: UserDefaults!
    private var root: URL { tmp.url.appendingPathComponent("公共", isDirectory: true) }

    override func setUp() async throws {
        tmp = try TempDir("aw-builtin-sound")
        defaults = UserDefaults(suiteName: "aw-builtin-sound-\(UUID().uuidString)")
    }

    // MARK: 随 App 的目录

    func testShippedCatalogIsConsistent() throws {
        let library = BuiltinSounds.shared
        XCTAssertEqual(library.sounds.count, 987)
        for (kind, count) in ["music": 300, "ambience": 294, "sfx": 393] {
            XCTAssertEqual(library.sounds.filter { $0.kind == kind }.count, count)
            XCTAssertEqual(URL(string: library.releases[kind] ?? "")?.scheme, "https")
        }
        for key in [\BuiltinSound.id, \.name, \.sha256, \.fingerprint] {
            XCTAssertEqual(Set(library.sounds.map { $0[keyPath: key] }).count, 987)
        }
        for sound in library.sounds { XCTAssertNoThrow(try sound.asset.validate(), sound.id) }
    }

    /// 自动建议的每种事件都有素材，首选素材确实属于这种事件。
    func testEverySuggestedEventHasAPreferredSound() throws {
        let library = BuiltinSounds.shared
        for (event, kind) in SoundDirector.kinds {
            let found = library.matches(event: event, kind: kind)
            XCTAssertGreaterThanOrEqual(found.count, 3, event)
            XCTAssertEqual(found.first?.id, library.defaults[event], event)
            XCTAssertEqual(Set(found.map(\.id)).count, found.count)
        }
    }

    func testFilterCombinesConditions() {
        let library = sample(3).0
        XCTAssertEqual(library.filter(kind: "sfx", group: "", text: "").count, 3)
        XCTAssertEqual(library.filter(kind: "music", group: "", text: "").count, 0)
        XCTAssertEqual(library.filter(kind: "", group: "开门", text: "素材1").map(\.id), ["sfx-1"])
        XCTAssertEqual(library.groups(kind: "sfx"), ["开门"])
    }

    // MARK: 安装

    func testInstallMatchesPublishedFingerprintAndCopiesIntoProject() async throws {
        let (library, files) = sample(1), sound = library.sounds[0]
        let store = store(library, files)
        let project = tmp.url.appendingPathComponent("书", isDirectory: true)
        try FileManager.default.createDirectory(at: project, withIntermediateDirectories: true)
        let asset = try await store.obtain(sound, for: project)
        XCTAssertEqual(asset, sound.asset)
        XCTAssertTrue(store.isInstalled(sound))
        XCTAssertNoThrow(try SoundFiles.check(asset, root: project))
        XCTAssertNoThrow(try SoundFiles.check(asset, root: root))
        let leftovers = try FileManager.default.contentsOfDirectory(atPath: root.appendingPathComponent("sounds").path)
        XCTAssertFalse(leftovers.contains { $0.hasSuffix(".flac") || $0.hasSuffix(".pcm-part") })
    }

    func testDamagedDownloadIsRejectedAndCanBeRetried() async throws {
        let (library, files) = sample(1), sound = library.sounds[0]
        let broken = store(library, [sound.id: files[sound.id]!.dropLast() + Data([1])])
        await assertThrows { _ = try await broken.obtain(sound) }
        XCTAssertFalse(broken.isInstalled(sound))
        XCTAssertEqual(broken.failed.map(\.id), [sound.id])
        let retry = store(library, files)
        _ = try await retry.obtain(sound)
        XCTAssertTrue(retry.failed.isEmpty)
    }

    /// 公共库里的文件丢了，重新下载能修好，指纹不变。
    func testMissingFileIsDownloadedAgain() async throws {
        let (library, files) = sample(1), sound = library.sounds[0], store = store(library, files)
        let asset = try await store.obtain(sound)
        try FileManager.default.removeItem(at: asset.rawURL(in: root))
        await store.refresh()
        XCTAssertFalse(store.isInstalled(sound))
        let again = try await store.obtain(sound)
        XCTAssertEqual(again.fingerprint, asset.fingerprint)
        XCTAssertNoThrow(try SoundFiles.check(again, root: root))
        let index = try SoundFiles.index(SoundFiles.folder(root))
        XCTAssertEqual(index.filter { $0.id == asset.id }.count, 1)
    }

    private func book(_ name: String = "书") throws -> URL {
        let url = tmp.url.appendingPathComponent(name, isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        return url
    }

    /// 项目里那份坏了，公共库还有：断网也能修好。删掉公共库的，项目照常用。
    func testProjectCopyIsRepairedOfflineAndOutlivesTheSharedOne() async throws {
        let (library, files) = sample(1), sound = library.sounds[0], project = try book()
        let online = store(library, files)
        let asset = try await online.obtain(sound, for: project)
        let raw = asset.rawURL(in: project)
        try Data(count: Int(sound.installedBytes)).write(to: raw)
        let offline = store(library, [:])
        let fixed = try await offline.obtain(sound, for: project)
        XCTAssertEqual(fixed, asset)
        XCTAssertNoThrow(try SoundFiles.check(fixed, root: project))
        XCTAssertEqual(try SoundFiles.index(SoundFiles.folder(project)).count, 1)
        try await offline.remove(sound)
        XCTAssertFalse(offline.isInstalled(sound))
        let again = try await offline.obtain(sound, for: project)
        XCTAssertEqual(again, asset)
    }

    /// 同编号、不同内容时报错，绝不写出重复编号（那会让整个素材库读不出来）。
    func testSameIDWithOtherContentIsRefused() async throws {
        let (library, files) = sample(2), sound = library.sounds[0], project = try book()
        var other = library.sounds[1].asset
        other = SoundAsset(id: sound.assetID, name: other.name, kind: other.kind, frames: other.frames,
                           fingerprint: other.fingerprint, tags: other.tags, originalRate: 48_000, originalChannels: 1,
                           source: "", license: "x", shareable: true)
        let folder = try SoundFiles.folder(project)
        try SoundFiles.save([other], in: folder)
        let store = store(library, files)
        await assertThrows { _ = try await store.obtain(sound, for: project) }
        XCTAssertEqual(try SoundFiles.index(folder), [other])
    }

    /// 用户自己导入过同样的内容：算已有，但不能从内置栏删掉。
    func testRemoveKeepsTheSameAudioImportedByTheUser() async throws {
        let (library, files) = sample(1), sound = library.sounds[0], sounds = SoundLibrary()
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        let file = tmp.url.appendingPathComponent("我的.flac")
        try files[sound.id]!.write(to: file)
        let own = try await sounds.importFile(projectURL: root, fileURL: file, name: "我的", kind: "sfx", tags: [],
                                              license: "自用", shareable: false)
        XCTAssertEqual(own.fingerprint, sound.fingerprint)
        let store = store(library, [:])
        await store.refresh()
        XCTAssertTrue(store.isInstalled(sound))
        XCTAssertFalse(store.canRemove(sound))
        try await store.remove(sound)
        XCTAssertNoThrow(try SoundFiles.check(own, root: root))
        XCTAssertTrue(store.isInstalled(sound))
    }

    /// 停止后马上再下载：全部下完，提示不残留。
    func testDownloadAgainRightAfterStopping() async throws {
        let (library, files) = sample(8)
        let store = BuiltinSoundStore(library: library, root: root, sounds: SoundLibrary(), defaults: defaults, fetch: { url in
            try await Task.sleep(for: .milliseconds(30))
            return files[url.deletingPathExtension().lastPathComponent]!
        }, available: { nil })
        store.download(library.sounds)
        try await Task.sleep(for: .milliseconds(5))
        store.cancel()
        XCTAssertNotNil(store.message)
        store.download(library.sounds)
        await store.waitUntilIdle()
        XCTAssertEqual(store.installed.count, 8)
        XCTAssertNil(store.message)
        XCTAssertEqual(store.total, 0)
    }

    /// 分享时自动带上内置素材；本地那份坏了就不带，对方可以重新下载，不拦住整个分享。
    func testShareCarriesBuiltinSoundsAndSkipsDamagedOnes() async throws {
        let (library, files) = sample(1), project = try book(), store = store(library, files)
        let asset = try await store.obtain(library.sounds[0], for: project), refs = [SoundReference(asset)]
        let good = try book("好"), bad = try book("坏")
        XCTAssertEqual(try SoundShare.copy(from: project, to: good, selected: [], references: refs), 1)
        XCTAssertNoThrow(try SoundFiles.check(asset, root: good))
        try Data([0]).write(to: asset.rawURL(in: project))
        XCTAssertEqual(try SoundShare.copy(from: project, to: bad, selected: [], references: refs), 0)
    }

    func testSimultaneousRequestsDownloadOnce() async throws {
        let (library, files) = sample(1), sound = library.sounds[0], counter = Counter()
        let store = BuiltinSoundStore(library: library, root: root, sounds: SoundLibrary(), defaults: defaults, fetch: { _ in
            await counter.add()
            try await Task.sleep(for: .milliseconds(50))
            return files[sound.id]!
        }, available: { nil })
        async let a = store.obtain(sound)
        async let b = store.obtain(sound)
        _ = try await (a, b)
        let count = await counter.value
        XCTAssertEqual(count, 1)
    }

    func testBatchKeepsGoingAfterAFailure() async throws {
        let (library, files) = sample(6)
        let store = store(library, files.filter { $0.key != "sfx-2" })
        store.download(library.sounds)
        await store.waitUntilIdle()
        XCTAssertEqual(store.installed.count, 5)
        XCTAssertEqual(store.failed.map(\.id), ["sfx-2"])
        XCTAssertNotNil(store.message)
        XCTAssertFalse(store.isRunning)
    }

    func testNotEnoughSpaceStopsBeforeDownloading() async throws {
        let (library, files) = sample(1)
        let store = store(library, files, available: 10)
        store.download(library.sounds)
        XCTAssertFalse(store.isRunning)
        XCTAssertTrue(store.message?.contains("磁盘空间不足") == true)
        await assertThrows { _ = try await store.obtain(library.sounds[0]) }
    }

    func testMirrorReplacesTheAddressAndMustBeHTTPS() async throws {
        let (library, files) = sample(1), sound = library.sounds[0], seen = Counter()
        let store = BuiltinSoundStore(library: library, root: root, sounds: SoundLibrary(), defaults: defaults, fetch: { url in
            XCTAssertEqual(url.absoluteString, "https://mirror.example/a/sfx-0.flac")
            await seen.add()
            return files[sound.id]!
        }, available: { nil })
        store.mirror = "http://mirror.example/a"
        await assertThrows { _ = try await store.obtain(sound) }
        store.mirror = "https://mirror.example/a"
        _ = try await store.obtain(sound)
        let count = await seen.value
        XCTAssertEqual(count, 1)
    }

    func testDownloadedSoundCannotBeEditedButCanBeRemoved() async throws {
        let (library, files) = sample(1), sounds = SoundLibrary()
        let store = BuiltinSoundStore(library: library, root: root, sounds: sounds, defaults: defaults,
                                      fetch: { _ in files["sfx-0"]! }, available: { nil })
        let asset = try await store.obtain(library.sounds[0])
        await assertThrows {
            _ = try await sounds.update(asset, projectURL: self.root, name: "改", tags: [], license: "x", credit: "", shareable: true)
        }
        try await sounds.remove(asset, projectURL: root)
        await store.refresh()
        XCTAssertFalse(store.isInstalled(library.sounds[0]))
    }

    /// 从正式地址下载每类一个并装进项目。要联网，平时跳过。
    func testDownloadsFromThePublishedReleases() async throws {
        try XCTSkipUnless(ProcessInfo.processInfo.environment["AW_TEST_SOUND_DOWNLOAD"] == "1", "未设置 AW_TEST_SOUND_DOWNLOAD")
        let store = BuiltinSoundStore(root: root, sounds: SoundLibrary(), defaults: defaults), project = try book()
        for kind in ["music", "ambience", "sfx"] {
            let sound = try XCTUnwrap(store.library.sounds.last { $0.kind == kind })
            let asset = try await store.obtain(sound, for: project)
            XCTAssertNoThrow(try SoundFiles.check(asset, root: project))
            let preview = try SoundAudio.preview(asset, project: project)
            defer { try? FileManager.default.removeItem(at: preview) }
            XCTAssertEqual(try AVAudioPlayer(contentsOf: preview).duration, sound.duration, accuracy: 0.1)
        }
    }

    // MARK: 建议

    /// 用户自己的素材优先，其次内置素材库，最后才是程序合成的预设。
    func testSuggestionPrefersOwnThenLibraryThenSynthetic() throws {
        let library = sample(2).0
        let item = SoundSuggestion(uid: "a", segmentID: 1, evidence: "门开了", subject: "门", event: "开门", tense: "过去",
                                   occurred: true, kind: "sfx", prompt: "")
        let preset = asset(id: SoundPreset.door.id, name: "木门轻启"), own = asset(id: "mine", name: "我的开门声")
        XCTAssertEqual(item.choice(in: [preset, own], library: library), .local(own))
        XCTAssertEqual(item.choice(in: [preset], library: library), .builtin(library.sounds[0]))
        XCTAssertEqual(item.choice(in: [preset], library: BuiltinSounds(sounds: [], releases: [:])), .local(preset))
        var chosen = item
        chosen.preferredID = library.sounds[1].assetID
        XCTAssertEqual(chosen.choice(in: [own], library: library), .builtin(library.sounds[1]))
        // 已经在项目里的内置素材直接用本地那份。
        XCTAssertEqual(chosen.choice(in: [own, library.sounds[1].asset], library: library), .local(library.sounds[1].asset))
    }

    // MARK: 工具

    private func asset(id: String, name: String) -> SoundAsset {
        SoundAsset(id: id, name: name, kind: "sfx", frames: 1, fingerprint: String(repeating: "a", count: 64), tags: ["开门"],
                   originalRate: 48_000, originalChannels: 1, source: "", license: "x", shareable: true)
    }

    private func store(_ library: BuiltinSounds, _ files: [String: Data], available: Int64? = nil) -> BuiltinSoundStore {
        BuiltinSoundStore(library: library, root: root, sounds: SoundLibrary(), defaults: defaults, fetch: { url in
            guard let data = files[url.deletingPathExtension().lastPathComponent] else { throw BuiltinSoundFailure.missing }
            return data
        }, available: { available })
    }

    /// 现做几个 16 位单声道 FLAC，指纹按发布脚本的算法（样本 / 32768，复制到左右声道）独立算出。
    private func sample(_ count: Int) -> (BuiltinSounds, [String: Data]) {
        var sounds: [BuiltinSound] = [], files: [String: Data] = [:]
        for n in 0..<count {
            let samples = (0..<4800).map { Int16(truncatingIfNeeded: $0 * (n + 3) * 7) }
            let url = tmp.url.appendingPathComponent("\(UUID().uuidString).flac")
            let format = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 48_000, channels: 1, interleaved: true)!
            let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 4800)!
            buffer.frameLength = 4800
            for (at, value) in samples.enumerated() { buffer.int16ChannelData![0][at] = value }
            try! AVAudioFile(forWriting: url, settings: [AVFormatIDKey: kAudioFormatFLAC, AVSampleRateKey: 48_000,
                                                         AVNumberOfChannelsKey: 1, AVLinearPCMBitDepthKey: 16],
                             commonFormat: .pcmFormatInt16, interleaved: true).write(from: buffer)
            let data = try! Data(contentsOf: url)
            let pcm = samples.flatMap { [Float($0) / 32_768, Float($0) / 32_768] }.withUnsafeBytes { Data($0) }
            sounds.append(BuiltinSound(id: "sfx-\(n)", kind: "sfx", group: "开门", name: "素材\(n)", tags: ["开门"],
                                       frames: 4800, channels: 1, bytes: Int64(data.count),
                                       sha256: SoundFiles.hex(SHA256.hash(data: data)),
                                       fingerprint: SoundFiles.hex(SHA256.hash(data: pcm)), model: "测试"))
            files["sfx-\(n)"] = data
        }
        return (BuiltinSounds(sounds: sounds, releases: ["sfx": "https://example.com/v1/"]), files)
    }

    private func assertThrows(_ body: () async throws -> Void, line: UInt = #line) async {
        do { try await body(); XCTFail("应当失败", line: line) } catch {}
    }
}

private actor Counter {
    private(set) var value = 0
    func add() { value += 1 }
}
