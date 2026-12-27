// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import XCTest
@testable import Audiowright

/// 公共素材库跟着“设置 → 存放位置 → 素材库”走。
@MainActor
final class SoundLibraryMoveTests: XCTestCase {
    private var tmp: TempDir!
    private let sounds = SoundLibrary()
    private var old: URL { SoundLibrary.location(in: tmp.url.appendingPathComponent("旧")) }
    private var new: URL { SoundLibrary.location(in: tmp.url.appendingPathComponent("新")) }
    private let offline = SoundLibrary.location(in: URL(fileURLWithPath: "/Volumes/没有这块盘-\(UUID().uuidString)"))

    override func setUp() async throws { tmp = try TempDir("aw-sound-move") }

    private func exists(_ url: URL) -> Bool { FileManager.default.fileExists(atPath: url.path) }

    /// 往素材库里放一个用户自己的素材。
    @discardableResult
    private func add(to root: URL, seed: Float = 0.1) async throws -> SoundAsset {
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        let file = tmp.url.appendingPathComponent("\(UUID().uuidString).f32")
        try [Float](repeating: seed, count: 960).withUnsafeBytes { Data($0) }.write(to: file)
        return try await sounds.importFile(projectURL: root, fileURL: file, name: "钟", kind: "sfx", tags: [],
                                           license: "自用", shareable: false)
    }

    private func model() -> (AppModel, BuiltinSoundStore) {
        let settings = AppSettings(defaults: .standard, persist: false)
        settings.soundLibrary = old
        let model = AppModel(settings: settings, recents: RecentProjectsStore(fileURL: tmp.url.appendingPathComponent("r.json")),
                             client: nil, configBox: ServiceConfigBox(settings.serviceConfig), makeEngine: { FakeEngine() })
        let store = BuiltinSoundStore(library: BuiltinSounds(sounds: [], releases: [:]), root: old, sounds: sounds,
                                      defaults: UserDefaults(suiteName: "aw-sound-move-\(UUID().uuidString)")!)
        return (model, store)
    }

    func testLocationComesFromTheSetting() throws {
        let suite = "aw-test-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        XCTAssertEqual(AppSettings.savedSoundLibrary(defaults), AppSettings.defaultSoundLibrary)
        let settings = AppSettings(defaults: defaults)
        settings.soundLibrary = new
        XCTAssertEqual(AppSettings.savedSoundLibrary(defaults), new)
        XCTAssertEqual(SoundLibrary.location(in: URL(fileURLWithPath: "/a/b")).path, "/a/b/SoundLibrary")
        XCTAssertEqual(SoundLibrary.location(in: URL(fileURLWithPath: "/a/SoundLibrary")).path, "/a/SoundLibrary")
    }

    /// 同一磁盘改名、跨磁盘复制，结果一样：新位置完好，原来的不留。
    func testMovesOnTheSameDiskAndAcrossDisks() async throws {
        for copying in [false, true] {
            let (model, store) = model()
            let asset = try await add(to: old)
            await model.changeSoundLibrary(to: new, sounds: sounds, store: store, copying: copying)
            XCTAssertNil(model.soundsNotice)
            XCTAssertEqual(model.settings.soundLibrary, new)
            XCTAssertEqual(store.root, new)
            XCTAssertNoThrow(try SoundFiles.check(asset, root: new))
            XCTAssertEqual(try SoundFiles.index(SoundFiles.folder(new, create: false)).map(\.id), [asset.id])
            XCTAssertFalse(exists(old))
            XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: new.path), ["sounds"], "不留临时目录")
            try FileManager.default.removeItem(at: new)
        }
    }

    /// 真的跨到另一块磁盘。用 AW_TEST_OTHER_DISK 指定那块盘上的一个空文件夹，平时跳过。
    func testMovesToAnotherDiskAndBack() async throws {
        let path = ProcessInfo.processInfo.environment["AW_TEST_OTHER_DISK"] ?? ""
        try XCTSkipIf(path.isEmpty, "未设置 AW_TEST_OTHER_DISK")
        let (model, store) = model(), asset = try await add(to: old)
        let other = SoundLibrary.location(in: URL(fileURLWithPath: path))
        await model.changeSoundLibrary(to: other, sounds: sounds, store: store)
        XCTAssertNil(model.soundsNotice)
        XCTAssertNoThrow(try SoundFiles.check(asset, root: other))
        XCTAssertFalse(exists(old))
        await model.changeSoundLibrary(to: old, sounds: sounds, store: store)
        XCTAssertNil(model.soundsNotice)
        XCTAssertNoThrow(try SoundFiles.check(asset, root: old))
        XCTAssertFalse(exists(other))
    }

    func testFailureKeepsTheOldLocation() async throws {
        let (model, store) = model(), asset = try await add(to: old)
        let blocked = new.appendingPathComponent("sounds/别人的.txt")
        try FileManager.default.createDirectory(at: blocked.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("x".utf8).write(to: blocked)
        for target in [offline, SoundLibrary.location(in: old.appendingPathComponent("sounds")), new] {
            await model.changeSoundLibrary(to: target, sounds: sounds, store: store)
            XCTAssertNotNil(model.soundsNotice, target.path)
            XCTAssertEqual(model.settings.soundLibrary, old)
            XCTAssertEqual(store.root, old)
            XCTAssertNoThrow(try SoundFiles.check(asset, root: old))
        }
        XCTAssertTrue(exists(blocked))
        XCTAssertFalse(model.movingSounds)
    }

    /// 新位置已有素材库：改用它，两边的素材都在。
    func testExistingLibraryIsUsedAsIs() async throws {
        let (model, store) = model()
        let first = try await add(to: old), second = try await add(to: new, seed: 0.2)
        await model.changeSoundLibrary(to: new, sounds: sounds, store: store)
        XCTAssertEqual(model.settings.soundLibrary, new)
        XCTAssertTrue(model.soundsNotice?.contains(old.path) == true)
        XCTAssertNoThrow(try SoundFiles.check(first, root: old))
        XCTAssertNoThrow(try SoundFiles.check(second, root: new))
    }

    /// 磁盘没接上：说清原因，不在别处新建；之后可以先换到别的位置用。
    func testDisconnectedDiskIsReportedAndCanBeLeft() async throws {
        let (model, store) = model()
        model.settings.soundLibrary = offline
        do {
            _ = try await sounds.present(root: offline)
            XCTFail("应当失败")
        } catch { XCTAssertEqual(error.localizedDescription, SoundError.offline.localizedDescription) }
        await model.changeSoundLibrary(to: new, sounds: sounds, store: store)
        XCTAssertEqual(model.settings.soundLibrary, new)
        XCTAssertTrue(model.soundsNotice?.contains("没有连接") == true)
        XCTAssertFalse(exists(offline))
    }

    /// 搬移期间不能下载，下载期间不能搬移。
    func testMovingAndDownloadingExcludeEachOther() async throws {
        let (model, store) = model()
        let sound = BuiltinSound(id: "sfx-1", kind: "sfx", group: "", name: "测试", tags: [], frames: 1, channels: 1, bytes: 1,
                                 sha256: "", fingerprint: String(repeating: "a", count: 64), model: "")
        try await store.relocate {
            do { _ = try await store.obtain(sound); XCTFail("应当失败") } catch {}
            store.download([sound])
            XCTAssertFalse(store.isRunning)
            return old
        }
        let slow = BuiltinSoundStore(library: BuiltinSounds(sounds: [sound], releases: ["sfx": "https://example.com/"]), root: old,
                                     sounds: sounds, defaults: UserDefaults(suiteName: "aw-sound-move-\(UUID().uuidString)")!,
                                     fetch: { _ in try await Task.sleep(for: .milliseconds(100)); return Data() }, available: { nil })
        slow.download([sound])
        await model.changeSoundLibrary(to: new, sounds: sounds, store: slow)
        XCTAssertEqual(model.settings.soundLibrary, old)
        XCTAssertNotNil(model.soundsNotice)
        await slow.waitUntilIdle()
    }
}
