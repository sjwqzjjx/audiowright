// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import XCTest
@testable import Audiowright

/// 声音库跟着“设置 → 存放位置 → 声音库”走。
final class VoiceVaultMoveTests: XCTestCase {
    private let base = FileManager.default.temporaryDirectory.appendingPathComponent("aw-move-\(UUID().uuidString)")
    private let pcm = Data(repeating: 0x3e, count: 2_400 * 4)
    private var old: URL { VoiceVault.location(in: base.appendingPathComponent("旧")) }
    private var new: URL { VoiceVault.location(in: base.appendingPathComponent("新")) }
    private let offline = VoiceVault.location(in: URL(fileURLWithPath: "/Volumes/没有这块盘-\(UUID().uuidString)/书"))

    override func tearDownWithError() throws {
        if exists(base) { try FileManager.default.removeItem(at: base) }
    }

    private func exists(_ url: URL) -> Bool { FileManager.default.fileExists(atPath: url.path) }

    @discardableResult
    private func save(_ vault: VoiceVault, _ text: String = "早上好", original: String = "录音") throws -> VoiceRecord {
        try vault.save(name: "旁白", language: "zh", source: "录音.wav", original: Data(original.utf8), pcm: pcm,
                       transcript: text, consent: .authorized(owner: "李", license: "可用", proof: Data("证明".utf8)))
    }

    /// 升级前声音库在项目目录里：没单独选过就还在那里，之后换项目目录也不会丢。
    @MainActor
    func testLocationSurvivesChangingTheProjectsDirectory() throws {
        let suite = "aw-test-\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        XCTAssertEqual(AppSettings.savedProjectsDirectory(defaults), AppSettings.defaultProjectsDirectory)
        defaults.set("/tmp/书", forKey: AppSettings.projectsKey)
        XCTAssertEqual(AppSettings.savedVoiceVault(defaults).path, "/tmp/书/VoiceVault")
        let settings = AppSettings(defaults: defaults)
        settings.projectsDirectory = URL(fileURLWithPath: "/tmp/别处")
        XCTAssertEqual(settings.voiceVault.path, "/tmp/书/VoiceVault")
        XCTAssertEqual(AppSettings.savedVoiceVault(defaults).path, "/tmp/书/VoiceVault")
        settings.voiceVault = new
        XCTAssertEqual(AppSettings.savedVoiceVault(defaults).path, new.path)
        XCTAssertEqual(AppSettings(defaults: defaults).voiceVault.path, new.path)
        XCTAssertEqual(VoiceVault.location(in: new), new, "直接选中声音库文件夹时就用它")
    }

    func testMoveKeepsVoicesAndRevocations() throws {
        let vault = VoiceVault(root: old)
        let kept = try save(vault)
        XCTAssertEqual(try vault.relocate(to: new), .moved)
        XCTAssertFalse(exists(old))
        XCTAssertEqual(try vault.reference(for: kept.id).pcm, pcm)
        try vault.revoke(kept.id)
        XCTAssertEqual(try vault.relocate(to: old), .moved)
        XCTAssertThrowsError(try vault.reference(for: kept.id))
        XCTAssertThrowsError(try save(vault, "再录"))
        XCTAssertEqual(try vault.relocate(to: old), .moved, "同一位置什么也不做")
        XCTAssertTrue(exists(old))
    }

    /// 跨磁盘不能改名，要复制、核对后再删原来的。
    func testCopyAcrossVolumes() throws {
        let id = try save(VoiceVault(root: old)).id
        let storage = VoiceVaultStorage(root: old)
        try storage.write(VoiceRecheck(known: [:], confirmed: ["甲"]))
        XCTAssertTrue(try storage.move(to: VoiceVaultStorage(root: new), copying: true))
        XCTAssertFalse(exists(old))
        XCTAssertFalse(exists(storage.recheckURL))
        XCTAssertEqual(try VoiceVaultStorage(root: new).recheck()?.confirmed, ["甲"])
        XCTAssertTrue(try VoiceVault(root: new).list().contains { $0.id == id })
        let left = try FileManager.default.contentsOfDirectory(atPath: new.deletingLastPathComponent().path)
        XCTAssertEqual(Set(left), ["VoiceVault", "VoiceVault.recheck.json"])
    }

    func testExistingLibraryIsNeverOverwritten() throws {
        let vault = VoiceVault(root: old)
        let mine = try save(vault)
        let theirs = try save(VoiceVault(root: new), "另一个")
        XCTAssertEqual(try vault.relocate(to: new), .existing(old))
        XCTAssertEqual(try vault.list().map(\.id), [theirs.id])
        XCTAssertEqual(try VoiceVault(root: old).list().map(\.id), [mine.id])
    }

    func testCannotMoveIntoItself() throws {
        let vault = VoiceVault(root: old)
        let voice = try save(vault)
        XCTAssertThrowsError(try vault.relocate(to: VoiceVault.location(in: old.appendingPathComponent("里面")))) {
            XCTAssertEqual($0 as? VoiceVaultError, .nested)
        }
        XCTAssertEqual(try vault.list().map(\.id), [voice.id])
    }

    func testDisconnectedDisk() throws {
        let vault = VoiceVault(root: old)
        let voice = try save(vault)
        XCTAssertThrowsError(try vault.relocate(to: offline)) { XCTAssertEqual($0 as? VoiceVaultError, .offline) }
        XCTAssertEqual(try vault.list().map(\.id), [voice.id], "搬不了就继续用原来的")
        // 磁盘没接上不能当成空的声音库。
        let lost = VoiceVault(root: offline)
        XCTAssertThrowsError(try lost.list()) { XCTAssertEqual($0 as? VoiceVaultError, .offline) }
        XCTAssertEqual(try lost.relocate(to: new), .unreachable(offline))
        XCTAssertTrue(try lost.list().isEmpty)
        XCTAssertThrowsError(try XpcTtsEngine.request(
            from: .init(text: "好", voiceId: voice.id, language: "zh", seed: 1), id: "1",
            vault: VoiceVault(root: offline))) {
            guard case .Unavailable = $0 as? EngineError else { return XCTFail("应暂停渲染，而不是逐句失败：\($0)") }
        }
    }

    func testFailedMoveLeavesTheOldLibraryAlone() throws {
        let vault = VoiceVault(root: old)
        let voice = try save(vault)
        try Data("不是文件夹".utf8).write(to: base.appendingPathComponent("新"))
        XCTAssertThrowsError(try vault.relocate(to: new))
        XCTAssertEqual(try vault.reference(for: voice.id).pcm, pcm)
    }

    /// 真的挂一块小磁盘：装得下就搬过去，装不下时原来的不受影响，也不留半成品。
    @MainActor
    func testRealSecondVolume() async throws {
        let disk = try SmallDisk(megabytes: 8)
        do { try checkMoves(to: disk) } catch { XCTFail("\(error)") }
        try await disk.eject()
    }

    private func checkMoves(to disk: SmallDisk) throws {
        let there = VoiceVault.location(in: disk.url)
        let vault = VoiceVault(root: old)
        let voice = try save(vault)
        XCTAssertEqual(try vault.relocate(to: there), .moved)
        XCTAssertFalse(exists(old))
        XCTAssertEqual(try vault.reference(for: voice.id).pcm, pcm)
        XCTAssertEqual(try vault.relocate(to: old), .moved)
        let big = try save(vault, "大文件", original: String(repeating: "声", count: 6 << 20))
        XCTAssertThrowsError(try vault.relocate(to: there))
        XCTAssertEqual(Set(try vault.list().map(\.id)), [voice.id, big.id])
        XCTAssertFalse(try FileManager.default.contentsOfDirectory(atPath: disk.url.path).contains { $0.contains("VoiceVault") })
    }

    /// 目录读不出不等于没有声音。
    func testUnreadableLibraryIsNotTreatedAsEmpty() throws {
        let vault = VoiceVault(root: old)
        let voice = try save(vault)
        let fm = FileManager.default
        try fm.setAttributes([.posixPermissions: 0o000], ofItemAtPath: old.path)
        defer { try? fm.setAttributes([.posixPermissions: 0o700], ofItemAtPath: old.path) }
        XCTAssertThrowsError(try vault.relocate(to: new))
        try fm.setAttributes([.posixPermissions: 0o700], ofItemAtPath: old.path)
        XCTAssertEqual(try vault.list().map(\.id), [voice.id])
    }

    /// 旧版本存在“应用程序支持”里的声音库，第一次使用时搬过来；搬不了就先用原来的。
    func testAdoptsTheFormerLocation() throws {
        let voice = try save(VoiceVault(root: old))
        XCTAssertEqual(try VoiceVault(root: offline, former: old).list().map(\.id), [voice.id])
        XCTAssertTrue(exists(old))
        XCTAssertEqual(try VoiceVault(root: new, former: old).list().map(\.id), [voice.id])
        XCTAssertFalse(exists(old))
        XCTAssertEqual(try VoiceVault(root: new, former: old).list().map(\.id), [voice.id])
    }

    @MainActor
    func testSettingFollowsTheVault() async throws {
        let settings = AppSettings(defaults: .standard, persist: false)
        settings.voiceVault = old
        let projects = settings.projectsDirectory
        let model = AppModel(settings: settings, recents: RecentProjectsStore(fileURL: base.appendingPathComponent("r.json")),
                             client: nil, configBox: ServiceConfigBox(settings.serviceConfig), makeEngine: { FakeEngine() })
        let vault = VoiceVault(root: old)
        try save(vault)
        await model.changeVoiceVault(to: offline, vault: vault)
        XCTAssertEqual(settings.voiceVault, old, "没搬成就不改设置")
        XCTAssertNotNil(model.voicesNotice)
        await model.changeVoiceVault(to: new, vault: vault)
        XCTAssertEqual(settings.voiceVault, new)
        XCTAssertEqual(settings.projectsDirectory, projects, "项目目录不受影响")
        XCTAssertNil(model.voicesNotice)
        XCTAssertTrue(exists(new))
    }
}
