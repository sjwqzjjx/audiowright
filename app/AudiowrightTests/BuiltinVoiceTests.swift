// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import XCTest
@testable import Audiowright

@MainActor
final class BuiltinVoiceTests: XCTestCase {
    private var tmp: TempDir!
    private var vault: VoiceVault!
    private var defaults: UserDefaults!

    override func setUp() async throws {
        tmp = try TempDir("aw-builtin")
        vault = VoiceVault(root: tmp.url.appendingPathComponent("声音库"))
        defaults = UserDefaults(suiteName: "aw-builtin-\(UUID().uuidString)")
    }

    // MARK: 随 App 的目录

    /// 目录里的编号必须能由内容重新算出来，否则装好后项目认不出它。
    func testShippedCatalogIsConsistent() throws {
        let library = BuiltinVoices.shared
        XCTAssertEqual(library.voices.count, 399)
        XCTAssertNotNil(URL(string: library.release)?.host)
        for voice in library.voices { XCTAssertEqual(try voice.manifest().id, voice.voiceID, voice.id) }
        for key in [\BuiltinVoice.id, \.name, \.voiceID, \.sha256, \.pcmHash] {
            XCTAssertEqual(Set(library.voices.map { $0[keyPath: key] }).count, 399)
        }
        let ids = Set(library.voices.map(\.id))
        XCTAssertTrue(library.voices.allSatisfy { ids.isSuperset(of: $0.similar) && !$0.uses.isEmpty })
        let starters = library.voices.filter(\.starter)
        XCTAssertTrue((25...35).contains(starters.count))
        XCTAssertTrue(starters.allSatisfy { $0.castable(in: "zh") })
        XCTAssertEqual(Set(starters.map(\.person)).count, 10, "推荐包男女老少都要有")
    }

    func testFilterCombinesConditions() {
        let all = BuiltinVoices.shared.voices
        var filter = BuiltinVoiceFilter()
        XCTAssertEqual(filter.apply(all, installed: []).count, 399)
        filter.dialect = "粤语"
        filter.gender = "女"
        let found = filter.apply(all, installed: [])
        XCTAssertFalse(found.isEmpty)
        XCTAssertTrue(found.allSatisfy { $0.dialect == "粤语" && $0.gender == "女" })
        filter.text = found[0].name
        XCTAssertEqual(filter.apply(all, installed: []).map(\.id), [found[0].id])
        filter.installedOnly = true
        XCTAssertTrue(filter.apply(all, installed: []).isEmpty)
        XCTAssertEqual(BuiltinVoiceFilter.options(all) { [$0.dialect] }.first, "普通话")
    }

    // MARK: 安装

    func testInstallGivesTheSameIdOnEveryComputerAndSurvivesRemoval() async throws {
        let (library, files) = sample(1)
        let voice = library.voices[0]
        let other = VoiceVault(root: tmp.url.appendingPathComponent("另一台"))
        for target in [vault!, other] {
            XCTAssertNil(try XCTUnwrap(target.install([(voice, files[voice.id]!)]).first))
            XCTAssertEqual(try target.list().map(\.id), [voice.voiceID])
            XCTAssertTrue(try target.list()[0].isUsable)
        }
        XCTAssertEqual(try vault.list(), try other.list())
        XCTAssertEqual(try vault.reference(for: voice.voiceID).transcript, voice.transcript)
        try vault.uninstall([voice.voiceID])
        XCTAssertTrue(try vault.list().isEmpty)
        XCTAssertThrowsError(try vault.reference(for: voice.voiceID))
        XCTAssertNil(try XCTUnwrap(vault.install([(voice, files[voice.id]!)]).first))
        try vault.checkUsable(voice.voiceID)
        // 再装一次不产生重复条目。
        _ = vault.install([(voice, files[voice.id]!)])
        XCTAssertEqual(try vault.list().count, 1)
    }

    func testDamagedFileIsRejectedWithoutAffectingOthers() throws {
        let (library, files) = sample(3)
        var broken = files[library.voices[1].id]!
        broken[broken.count - 1] ^= 1
        let results = vault.install([(library.voices[0], files[library.voices[0].id]!), (library.voices[1], broken),
                                     (library.voices[2], Data("<html>".utf8))])
        XCTAssertNil(results[0])
        XCTAssertNotNil(results[1])
        XCTAssertNotNil(results[2])
        XCTAssertEqual(try vault.list().map(\.id), [library.voices[0].voiceID])
    }

    func testRemovalKeepsUserVoices() throws {
        let (library, files) = sample(1)
        let mine = try vault.save(name: "我", language: "zh", source: "设计", original: Data("原件".utf8),
                                  pcm: Data(repeating: 0x3e, count: 9_600), transcript: "早上好",
                                  consent: .designed(prompt: "沉稳", model: "测试"))
        _ = vault.install([(library.voices[0], files[library.voices[0].id]!)])
        try vault.uninstall([library.voices[0].voiceID])
        XCTAssertEqual(try vault.list(), [mine])
    }

    func testOnlyPlainMono24kWaveIsRead() {
        let good = Self.wave(0.2, count: 4_000)
        XCTAssertEqual(WAV.mono24k(good)?.count, 16_000)
        XCTAssertNil(WAV.mono24k(good.prefix(100)))
        XCTAssertNil(WAV.mono24k(Data()))
        var stereo = good
        stereo[22] = 2
        XCTAssertNil(WAV.mono24k(stereo))
        XCTAssertNil(WAV.mono24k(WAV.float32(Data(count: 400), sampleRate: 24_000)))
    }

    // MARK: 下载

    func testDownloadInstallsAllAndRetriesOnlyFailures() async throws {
        let (library, files) = sample(20)
        let bad = library.voices[4].id
        let calls = Calls()
        let store = makeStore(library) { url in
            let id = url.deletingPathExtension().lastPathComponent
            if await calls.add(id) == 1, id == bad { throw BuiltinVoiceFailure.offline }
            return files[id]!
        }
        var finished = 0
        store.onFinished = { finished += 1 }
        store.download(library.voices)
        XCTAssertTrue(store.isRunning)
        XCTAssertEqual(store.total, 20)
        await store.waitUntilIdle()
        XCTAssertEqual(store.installed.count, 19)
        XCTAssertEqual(store.failed.map(\.id), [bad])
        XCTAssertNotNil(store.message)
        store.download(library.voices)
        await store.waitUntilIdle()
        XCTAssertEqual(store.installed.count, 20)
        XCTAssertTrue(store.failed.isEmpty)
        XCTAssertNil(store.message)
        let count = await calls.total
        XCTAssertEqual(count, 21, "已装好的不重复下载")
        XCTAssertEqual(try vault.list().count, 20)
        XCTAssertEqual(finished, 2)
    }

    func testCancelKeepsWhatIsInstalled() async throws {
        let (library, files) = sample(30)
        let store = makeStore(library) { url in
            let id = url.deletingPathExtension().lastPathComponent
            if Int(id.dropFirst())! >= 10 { try await Task.sleep(for: .seconds(60)) }
            return files[id]!
        }
        store.download(library.voices)
        try await waitUntil("装好几个") { store.installed.count >= 8 }
        store.cancel()
        await store.waitUntilIdle()
        XCTAssertFalse(store.isRunning)
        XCTAssertTrue(store.failed.isEmpty, "取消不算失败")
        XCTAssertTrue(store.phases.isEmpty)
        XCTAssertEqual(Set(try vault.list().map(\.id)), store.installed)
        XCTAssertLessThan(store.installed.count, 30)
    }

    /// 停止后也要刷新声音列表；收尾时再点下载不能丢。
    func testCancelStillRefreshesAndAcceptsNewRequests() async throws {
        let (library, files) = sample(30)
        let stopped = Calls()
        let store = makeStore(library) { url in
            let id = url.deletingPathExtension().lastPathComponent
            if Int(id.dropFirst())! >= 10, await stopped.total == 0 { try await Task.sleep(for: .seconds(60)) }
            return files[id]!
        }
        var refreshed = 0
        store.onFinished = { if !Task.isCancelled { refreshed += 1 } }
        store.download(library.voices)
        try await waitUntil("装好几个") { store.installed.count >= 8 }
        _ = await stopped.add("已停止")
        store.cancel()
        store.download(library.voices)
        await store.waitUntilIdle()
        XCTAssertEqual(refreshed, 2)
        XCTAssertEqual(store.installed.count, 30)
        XCTAssertEqual(try vault.list().count, 30)
    }

    /// 先试听一个、再批量下载：追加的也要并行。
    func testLaterRequestsRunInParallelAndUrgentGoesFirst() async throws {
        let (library, files) = sample(24)
        let load = Load()
        let store = makeStore(library) { url in
            let id = url.deletingPathExtension().lastPathComponent
            await load.begin()
            try await Task.sleep(for: .milliseconds(150))
            await load.end()
            return files[id]!
        }
        var order: [String] = []
        store.onSettled = { voice, ready in if ready { order.append(voice.id) } }
        XCTAssertTrue(store.downloadFirst(library.voices[0]))
        store.download(library.voices)
        try await waitUntil("开始") { store.phases.values.contains(.loading) }
        XCTAssertTrue(store.downloadFirst(library.voices[23]))
        await store.waitUntilIdle()
        XCTAssertEqual(store.installed.count, 24)
        let peak = await load.peak
        XCTAssertEqual(peak, 4)
        XCTAssertLessThan(try XCTUnwrap(order.firstIndex(of: "t23")), 12)
    }

    func testRevokedCopyDoesNotBlockTheRestOfTheBatch() throws {
        let (library, files) = sample(3)
        let first = library.voices[0]
        let copy = try vault.save(name: "自己导入的", language: "zh", source: "录音", original: files[first.id]!,
                                  pcm: WAV.mono24k(files[first.id]!)!, transcript: "别的",
                                  consent: .designed(prompt: "沉稳", model: "测试"))
        try vault.revoke(copy.id)
        let results = vault.install(library.voices.map { ($0, files[$0.id]!) })
        XCTAssertEqual(results.map { $0 == nil }, [false, true, true])
        XCTAssertEqual(try vault.health().unlisted, 0)
    }

    func testInstallsFromFolderWithoutNetwork() async throws {
        let (library, files) = sample(3)
        let folder = tmp.url.appendingPathComponent("下载好的/wav")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        for voice in library.voices.prefix(2) { try files[voice.id]!.write(to: folder.appendingPathComponent("\(voice.id).wav")) }
        let store = makeStore(library) { _ in XCTFail("不该联网"); throw BuiltinVoiceFailure.offline }
        store.install(from: tmp.url)
        XCTAssertFalse(store.isRunning)
        XCTAssertNotNil(store.message)
        store.install(from: folder.deletingLastPathComponent())
        await store.waitUntilIdle()
        XCTAssertEqual(store.installed.count, 2)
    }

    func testMirrorAndSpaceAreCheckedBeforeStarting() async throws {
        let (library, files) = sample(1)
        let seen = Calls()
        let store = makeStore(library) { url in
            _ = await seen.add(url.absoluteString)
            return files["t0"]!
        }
        store.mirror = "http://example.com/"
        store.download(library.voices)
        XCTAssertFalse(store.isRunning)
        XCTAssertNotNil(store.message)
        store.mirror = " https://mirror.example.com/voices/ "
        store.download(library.voices)
        await store.waitUntilIdle()
        let urls = await seen.names
        XCTAssertEqual(urls, ["https://mirror.example.com/voices/t0.wav"])
        XCTAssertEqual(makeStore(library) { _ in Data() }.mirror, store.mirror, "镜像地址要记住")

        let full = BuiltinVoiceStore(library: library, vault: vault, defaults: defaults,
                                     fetch: { _ in Data() }, available: { 1_000 })
        full.download(library.voices)
        XCTAssertFalse(full.isRunning)
        XCTAssertTrue(full.message?.contains("空间不足") == true)
    }

    // MARK: 选角

    func testCastingUsesAttributesAndSkipsDialects() throws {
        let all = BuiltinVoices.shared.voices
        let picked = [("普通话", "女", "青年"), ("普通话", "男", "老年"), ("粤语", "男", "青年"), ("英语", "男", "中年")].map { key in
            all.first { ($0.dialect, $0.gender, $0.age) == key }!
        }
        let records = try picked.map { try $0.manifest().record(evidence: Data()) }
        XCTAssertEqual(Set(VoiceCatalog.assignable(records, language: "zh").map(\.id)), Set(picked.prefix(2).map(\.voiceID)))
        XCTAssertEqual(VoiceCatalog.assignable(records, language: "en").map(\.id), [picked[3].voiceID])
        let substitutes = VoiceCatalog.assignable(Array(records.prefix(3)), language: "en")
        XCTAssertEqual(Set(substitutes.map(\.id)), Set(picked.prefix(2).map(\.voiceID)), "没有英语声音时用普通话的顶上")
        XCTAssertTrue(substitutes.allSatisfy { !$0.native })
        let roles = [VoiceRole(name: "老周", gender: .male, age: .elder, lineCount: 9, voiceId: nil),
                     VoiceRole(name: "小雨", gender: .female, age: .young, lineCount: 5, voiceId: nil)]
        let got = assignLibraryVoices(roles: roles, voices: VoiceCatalog.assignable(records, language: "zh"), narrator: nil)
        XCTAssertEqual(got, ["老周": picked[1].voiceID, "小雨": picked[0].voiceID])

        VoiceCatalog.update(records)
        defer { VoiceCatalog.update([]) }
        XCTAssertEqual(VoiceCatalog.fixedChoices(language: "zh").count, 4, "方言仍可手动指定")
        XCTAssertEqual(VoiceCatalog.option(picked[2].voiceID).group, "内置 · 粤语")
        let missing = VoiceCatalog.option(all.first { !picked.contains($0) }!.voiceID)
        XCTAssertTrue(missing.detail.contains("还没下载"))
    }

    /// 目录里每种语言都要能交给配音模型试读。
    func testEveryCatalogLanguageReachesTheModel() {
        let languages = Set(BuiltinVoices.shared.voices.map(\.language))
        XCTAssertEqual(languages, ["zh", "en", "ja"])
        XCTAssertEqual(Set(languages.map(XpcTtsEngine.modelLanguage)), ["chinese", "english", "japanese"])
        XCTAssertEqual(Set(languages.map(VoiceCatalog.sampleText)).count, 3)
    }

    // MARK: 辅助

    private actor Load {
        private var now = 0
        private(set) var peak = 0
        func begin() { now += 1; peak = max(peak, now) }
        func end() { now -= 1 }
    }

    private actor Calls {
        private(set) var names: [String] = []
        var total: Int { names.count }
        func add(_ name: String) -> Int {
            names.append(name)
            return names.filter { $0 == name }.count
        }
    }

    private func makeStore(_ library: BuiltinVoices, fetch: @escaping BuiltinVoiceStore.Fetch) -> BuiltinVoiceStore {
        BuiltinVoiceStore(library: library, vault: vault, defaults: defaults, fetch: fetch, available: { nil })
    }

    private func sample(_ count: Int) -> (BuiltinVoices, [String: Data]) {
        var files: [String: Data] = [:]
        let voices = (0..<count).map { i -> BuiltinVoice in
            let file = Self.wave(Double(i + 1) / 100, count: 4_800), text = "第 \(i) 句。"
            let pcmHash = VoiceManifest.hash(WAV.mono24k(file)!)
            files["t\(i)"] = file
            return BuiltinVoice(id: "t\(i)", name: "声音\(i)", language: "zh", dialect: "普通话", gender: "男", age: "青年",
                                uses: ["男角"], trait: "沉稳", seconds: 0.2, bytes: Int64(file.count),
                                sha256: VoiceManifest.hash(file), pcmHash: pcmHash, transcript: text, similar: [],
                                model: "测试", starter: false,
                                voiceID: "clone:\(UUID().uuidString.lowercased()):1:"
                                    + VoiceManifest.fingerprint(pcmHash: pcmHash, transcript: text))
        }
        return (BuiltinVoices(voices: voices, release: "https://example.com/v1/"), files)
    }

    private static func wave(_ level: Double, count: Int) -> Data {
        var data = Data()
        func put<T: FixedWidthInteger>(_ v: T) { withUnsafeBytes(of: v.littleEndian) { data.append(contentsOf: $0) } }
        data.append(contentsOf: Array("RIFF".utf8)); put(UInt32(36 + count * 2))
        data.append(contentsOf: Array("WAVEfmt ".utf8)); put(UInt32(16)); put(UInt16(1)); put(UInt16(1))
        put(UInt32(24_000)); put(UInt32(48_000)); put(UInt16(2)); put(UInt16(16))
        data.append(contentsOf: Array("data".utf8)); put(UInt32(count * 2))
        for i in 0..<count { put(Int16(sin(Double(i) / 9) * level * 32_000)) }
        return data
    }
}
