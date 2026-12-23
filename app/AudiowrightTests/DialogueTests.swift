// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import XCTest
@testable import Audiowright

final class DialogueTests: XCTestCase {
    private let lines = ["你好", "是吗", "好吧"].enumerated().map {
        DialogueLine(uid: String($0.offset), version: 1, text: $0.element, role: "甲", voice: "v", revision: 1,
                     language: "zh", renderKey: "key", parameters: ["seed": "1"])
    }
    private var marks: [[DialogueMark]] {
        lines.enumerated().map { n, line in
            let offset = n * 48_000
            return [.init(text: String(line.text.prefix(1)), start: offset + 480, end: offset + 24_000),
                    .init(text: String(line.text.suffix(1)), start: offset + 24_000, end: offset + 47_520)]
        }
    }
    private func scene() throws -> DialogueMaster {
        var pcm = [Float](repeating: 0.3, count: 144_000)
        for at in [50_400, 96_000] { pcm.replaceSubrange(at-480..<at+480, with: repeatElement(0, count: 960)) }
        return try DialogueMaster(lines: lines, pcm: pcm, marks: marks)
    }

    func testSnapAndExtendAndRejectWrongScript() throws {
        let s = try scene()
        XCTAssertEqual(s.cuts, [0, 50_400, 96_000, 144_000])
        XCTAssertEqual(s.samples, s.original)
        XCTAssertEqual(s.index(at: 50_400), 1)
        XCTAssertNil(s.index(at: 144_000))
        XCTAssertTrue(s.subtitles.contains("00:00:01,050 --> 00:00:02,000"))
        XCTAssertThrowsError(try DialogueMaster(lines: lines, pcm: s.original, marks: marks.reversed()))
        XCTAssertThrowsError(try DialogueMaster(lines: lines, pcm: s.original, marks: []))
    }

    func testOneFailedLineOnlyAndRetimedFollowAlong() throws {
        var s = try scene()
        let original = s.original
        let replacement = [Float](repeating: 0.2, count: 60_000)
        try s.check(["你好！", "错", "好吧"], limits: .init(), fallback: Array(repeating: replacement, count: 3))
        XCTAssertEqual(s.review, [1])
        XCTAssertEqual(s.original, original)
        XCTAssertEqual(s.samples, Array(original.prefix(50_400)) + replacement + original.suffix(48_000))
        XCTAssertEqual(s.index(at: 110_399), 1)
        XCTAssertEqual(s.index(at: 110_400), 2)
        XCTAssertTrue(s.subtitles.contains("00:00:02,300 --> 00:00:03,300"))
        XCTAssertEqual(s.cuts, [0, 50_400, 96_000, 144_000])
    }

    func testOverlapAndThresholds() throws {
        var m = marks
        m[0][1].end = 49_000
        let pcm = [Float](repeating: 0.3, count: 144_000)
        var s = try DialogueMaster(lines: lines, pcm: pcm, marks: m)
        XCTAssertEqual(s.overlaps, [1])
        let clips = Array(repeating: Array(pcm.prefix(48_000)), count: 3)
        try s.check(lines.map(\.text), limits: .init(), fallback: clips)
        XCTAssertEqual(s.review, [0, 1, 2])
        var clean = try scene()
        var changed = clips
        changed[1] = Array(pcm.prefix(91_200))
        try clean.check(lines.map(\.text), limits: .init(), fallback: changed)
        XCTAssertEqual(clean.review, [1])
        var looser = DialogueLimits()
        looser.duration = 2.1
        try clean.check(lines.map(\.text), limits: looser, fallback: changed)
        XCTAssertEqual(clean.review, [])
        XCTAssertEqual(clean.samples, clean.original)
    }

    func testLowBudgetAndLanguageAndSpeakerLimits() {
        XCTAssertTrue(DialogueMaster.defaultReason(lines, budgetMB: 4096).contains("内存"))
        var mixed = lines
        mixed[1].language = "fr"
        XCTAssertTrue(DialogueMaster.defaultReason(mixed, budgetMB: 8192).contains("语言"))
        let cast = (0..<5).map { i in var l = lines[0]; l.role = String(i); return l }
        XCTAssertTrue(DialogueMaster.defaultReason(cast, budgetMB: 8192).contains("角色"))
        XCTAssertTrue(DialogueMaster.defaultReason(lines, budgetMB: 8192).contains("逐句"))
    }

    func testVersionChangePersistsAndUndoRedoKeepsOriginal() throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: folder) }
        let store = DialogueStore(project: folder, scene: 3, lines: lines)
        var s = try scene()
        let original = s.original
        try store.save(s)
        var next = lines
        next[1].revision += 1
        let clips = Array(repeating: [Float](repeating: 0.1, count: 42_000), count: 3)
        try s.sync(next, clips: clips)
        XCTAssertEqual(s.review, [1])
        try store.save(s)
        XCTAssertEqual(try store.load()?.samples, s.samples)
        XCTAssertEqual(try store.move(-1).samples, original)
        XCTAssertEqual(try store.move(1).original, original)
        XCTAssertEqual(try store.load()?.lines, next)
    }
}

extension DialogueTests {
    func testRejectLinkedDirectoryAndCorruptBlob() throws {
        let fm = FileManager.default
        let root = fm.temporaryDirectory.appending(path: UUID().uuidString)
        try fm.createDirectory(at: root, withIntermediateDirectories: false)
        defer { try? fm.removeItem(at: root) }
        let store = DialogueStore(project: root, scene: 3, lines: lines)
        let master = try scene()
        try fm.createSymbolicLink(at: store.folder, withDestinationURL: root)
        XCTAssertThrowsError(try store.save(master))
        try fm.removeItem(at: store.folder)
        try store.save(master)
        let files = try fm.contentsOfDirectory(at: store.folder, includingPropertiesForKeys: nil)
        let blob = try XCTUnwrap(files.first { $0.pathExtension == "f32" })
        try Data([0]).write(to: blob)
        XCTAssertThrowsError(try store.load())
    }

    func testMarkersAndSceneIsolation() {
        XCTAssertEqual(DialogueProject.marked(["序", "[dialogue]", "甲", "乙", "[/dialogue]"]), 2...3)
        XCTAssertEqual(DialogueProject.marked(["序", "[对话]甲", "乙[/对话]", "尾"]), 1...2)
        XCTAssertNil(DialogueProject.marked(["[对话]", "甲"]))
        XCTAssertNil(DialogueProject.marked(["[对话]", "甲", "[/dialogue]"]))
    }

    func testRejectUnknownCloneBeforeReadback() throws {
        var rows = lines
        rows[0].voice = "clone:\(UUID().uuidString):1:" + String(repeating: "a", count: 64)
        let root = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        XCTAssertThrowsError(try DialogueProject.authorize(rows, vault: VoiceVault(root: root)))
    }

    func testRealM0MastersWhenPresent() throws {
        guard let path = ProcessInfo.processInfo.environment["AW_DIALOGUE_FIXTURE"] else {
            throw XCTSkip("未指定本地原创对照输出目录。")
        }
        for lang in ["zh", "en"] {
            for mode in ["short", "full"] {
                let url = URL(fileURLWithPath: path).appending(path: "\(lang)-\(mode)/master.wav")
                let file = try JSONDecoder().decode(DialogueAlignment.self,
                    from: Data(contentsOf: url.deletingPathExtension().appendingPathExtension("json")))
                let rows = file.texts.enumerated().map { i, text in
                    var line = lines[0]
                    line.uid = String(i)
                    line.language = lang
                    line.text = text
                    return line
                }
                let master = try DialogueAlignment.load(url, lines: rows)
                XCTAssertEqual(master.lines.count, lang == "zh" ? 10 : 12)
                XCTAssertEqual(master.cuts.first, 0)
                XCTAssertEqual(master.cuts.last, master.samples.count)
                XCTAssertTrue(master.levels.allSatisfy { $0 < -30 })
                XCTAssertThrowsError(try DialogueAlignment.load(url, lines: lines))
            }
        }
    }
}

extension DialogueTests {
    func testWAVExportRoundTrip() throws {
        let s = try scene()
        let file = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString + ".wav")
        defer { try? FileManager.default.removeItem(at: file) }
        try DialogueAudio.write(s.samples, to: file)
        let decoded = try DialogueAudio.decode(Data(contentsOf: file))
        XCTAssertEqual(decoded.count, s.samples.count)
        XCTAssertEqual(decoded.first, s.samples.first)
    }

    func testRealReadbackWhenPresent() async throws {
        let env = ProcessInfo.processInfo.environment
        guard let path = env["AW_DIALOGUE_FIXTURE"], let worker = env["AW_DIALOGUE_WORKER"],
              let models = env["AW_DIALOGUE_MODELS"] else { throw XCTSkip("未指定离线 ASR。") }
        let folder = URL(fileURLWithPath: path)
        let url = folder.appending(path: "zh-full/master.wav")
        let file = try JSONDecoder().decode(DialogueAlignment.self, from: Data(contentsOf: folder.appending(path: "zh-full/master.json")))
        let rows = file.texts.enumerated().map { i, text in
            var line = lines[0]
            line.uid = String(i)
            line.text = text
            return line
        }
        let master = try DialogueAlignment.load(url, lines: rows)
        let clips = try rows.indices.map { try DialogueAudio.decode(Data(contentsOf: folder.appending(path: "zh-line/\($0).wav"))) }
        let result = try await DialogueProject.review(master, clips: clips, limits: .init(),
            executable: URL(fileURLWithPath: worker), models: URL(fileURLWithPath: models))
        XCTAssertEqual(result.transcripts.count, 10)
        XCTAssertEqual(result.original, master.original)
        XCTAssertFalse(result.review.isEmpty)
        XCTAssertLessThan(result.review.count, 10)
        for i in result.review { XCTAssertEqual(result.patches[i], clips[i]) }
        let own = try DialogueMaster.assembled(rows, clips: clips)
        let checked = try await DialogueProject.review(own, clips: clips, limits: .init(),
            executable: URL(fileURLWithPath: worker), models: URL(fileURLWithPath: models))
        XCTAssertTrue(checked.patches.isEmpty)
    }
}

extension DialogueTests {
    func testExportHonorsPatchedTimelineAndNeverOverwrites() throws {
        let folder = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: folder) }
        var master = try scene()
        let clips = Array(repeating: [Float](repeating: 0.1, count: 42_000), count: 3)
        try master.sync(lines, clips: clips, force: 1)
        try DialogueProject.export(master, to: folder)
        XCTAssertThrowsError(try DialogueProject.export(master, to: folder))
        let audio = try DialogueAudio.decode(Data(contentsOf: folder.appending(path: "dialogue.wav")))
        XCTAssertTrue(audio == master.samples)
        XCTAssertEqual(try String(contentsOf: folder.appending(path: "dialogue.srt"), encoding: .utf8), master.subtitles)
    }
}

extension DialogueTests {
    func testStrictErrorAndSilenceLimitsAndWholeRedo() throws {
        let clips = Array(repeating: [Float](repeating: 0.1, count: 48_000), count: 3)
        var s = try scene()
        var limits = DialogueLimits()
        limits.percent = 50
        try s.check(["你们", "是吗", "好吧"], limits: limits, fallback: clips)
        XCTAssertEqual(s.review, [])
        limits.percent = 49
        try s.check(["你们", "是吗", "好吧"], limits: limits, fallback: clips)
        XCTAssertEqual(s.review, [0])
        let new = try DialogueMaster.assembled(lines, clips: clips)
        limits.silence = 0
        var next = new
        try next.check(lines.map(\.text), limits: limits, fallback: clips)
        XCTAssertEqual(next.review, [])
        let tmp = try TempDir("aw-whole")
        let store = DialogueStore(project: tmp.url, scene: 1, lines: lines)
        try store.save(s)
        try store.save(next)
        XCTAssertTrue(try store.move(-1).samples == s.samples)
        XCTAssertTrue(try store.move(1).samples == next.samples)
    }
}

extension DialogueTests {
    fileprivate var clips: [[Float]] { Array(repeating: [Float](repeating: 0.1, count: 48_000), count: 3) }

    /// 逐句母带的后备就是同一段缓存，换上去等于没换，只能标出来。
    func testAssembledMasterOnlyMarksBadLines() throws {
        var master = try DialogueMaster.assembled(lines, clips: clips)
        let before = master.samples
        try master.check(["你好", "错了", "好吧"], limits: .init(), fallback: clips)
        XCTAssertEqual(master.review, [1])
        XCTAssertTrue(master.patches.isEmpty)
        XCTAssertFalse(try XCTUnwrap(master.flags[1]).contains("换用"))
        XCTAssertEqual(master.samples, before)
        // 重新合成后正文版本变了，换成新声音，再次通过时去掉标记但保留新声音。
        var next = lines
        next[1].renderKey = "新成品"
        var fresh = clips
        fresh[1] = [Float](repeating: 0.2, count: 24_000)
        try master.sync(next, clips: fresh)
        XCTAssertEqual(master.transcripts[1], "")
        XCTAssertEqual(master.reviewSamples(1), fresh[1])
        try master.check(lines.map(\.text), limits: .init(), fallback: fresh)
        XCTAssertEqual(master.review, [])
        XCTAssertEqual(master.patches[1], fresh[1])
    }

    func testManualReplacementSurvivesAnotherCheck() throws {
        var master = try scene()
        try master.sync(lines, clips: clips, force: 1)
        let samples = master.samples
        try master.check(lines.map(\.text), limits: .init(), fallback: clips)
        XCTAssertEqual(master.samples, samples)
        XCTAssertEqual(master.kinds[1], .manual)
        XCTAssertEqual(master.review, [])
        // 自动换上的，放宽门槛后仍会退回原切片。
        try master.check(["错了", "是吗", "好吧"], limits: .init(), fallback: clips)
        XCTAssertEqual(master.kinds[0], .automatic)
        try master.check(lines.map(\.text), limits: .init(), fallback: clips)
        XCTAssertNil(master.patches[0])
    }

    func testPausesKeepSubtitlesOnTheVoiceAndAcknowledgeKeepsAudio() throws {
        var master = try DialogueMaster.assembled(lines, clips: clips, leads: [0, 24_000, 48_000])
        XCTAssertEqual(master.samples.count, 3 * 48_000 + 72_000)
        XCTAssertTrue(master.subtitles.contains("00:00:01,500 --> 00:00:02,500"))
        XCTAssertTrue(master.subtitles.contains("00:00:03,500 --> 00:00:04,500"))
        XCTAssertEqual(master.index(at: 48_000), 1)
        var next = lines
        next[1].version += 1
        try master.sync(next, clips: clips, leads: [0, 24_000, 48_000])
        XCTAssertTrue(master.subtitles.contains("00:00:01,500 --> 00:00:02,500"))
        XCTAssertEqual(master.review, [1])
        let samples = master.samples
        master.acknowledge(1)
        XCTAssertEqual(master.review, [])
        XCTAssertEqual(master.samples, samples)
        let tmp = try TempDir("aw-leads")
        let store = DialogueStore(project: tmp.url, scene: 1, lines: lines)
        try store.save(master)
        let loaded = try XCTUnwrap(store.load())
        XCTAssertEqual(loaded.subtitles, master.subtitles)
        XCTAssertEqual(loaded.kinds, master.kinds)
    }

    /// 场景重新标记后行 id 会变，历史按首尾句找，旧文件名也认得。
    func testHistoryFollowsAnchorsNotSceneRows() throws {
        let tmp = try TempDir("aw-scene-id")
        try DialogueStore(project: tmp.url, scene: 3, lines: lines).save(try scene())
        XCTAssertNotNil(try DialogueStore(project: tmp.url, scene: 9, lines: lines).load())
        let store = DialogueStore(project: tmp.url, scene: 9, lines: lines)
        let old = DialogueAudio.hash(Data("3|0|2".utf8))
        let index = try XCTUnwrap(FileManager.default.contentsOfDirectory(at: store.folder, includingPropertiesForKeys: nil)
            .first { $0.lastPathComponent.hasPrefix("range-") })
        try FileManager.default.moveItem(at: index, to: store.folder.appending(path: "3-\(old).json"))
        XCTAssertNotNil(try store.load())
        XCTAssertNil(try DialogueStore(project: tmp.url, scene: 3, lines: Array(lines.prefix(2))).load())
    }

    func testConfirmedExportReplacesOnlyItsOwnFolder() throws {
        let tmp = try TempDir("aw-dialogue-export")
        let folder = tmp.url.appending(path: "对白")
        let master = try scene()
        try DialogueProject.export(master, to: folder)
        try DialogueProject.export(DialogueMaster.assembled(lines, clips: clips), to: folder, replacing: true)
        XCTAssertEqual(try DialogueAudio.decode(Data(contentsOf: folder.appending(path: "dialogue.wav"))).count, 144_000)
        try Data([1]).write(to: folder.appending(path: "别的.txt"))
        XCTAssertThrowsError(try DialogueProject.export(master, to: folder, replacing: true))
        XCTAssertTrue(FileManager.default.fileExists(atPath: folder.appending(path: "别的.txt").path))
    }
}

extension DialogueTests {
    func testPauseOnlyChangeIsNoticedAndSynced() throws {
        let old = [0, 24_000, 24_000], new = [0, 24_000, 96_000]
        var master = try DialogueMaster.assembled(lines, clips: clips, leads: old)
        XCTAssertTrue(master.isCurrent(lines, leads: old))
        XCTAssertFalse(master.isCurrent(lines, leads: new), "停顿变了不能直接导出")
        try master.sync(lines, clips: clips, leads: new)
        XCTAssertEqual(master.samples.count, 3 * 48_000 + 120_000)
        XCTAssertTrue(master.isCurrent(lines, leads: new))
        XCTAssertTrue(master.subtitles.contains("00:00:04,500 --> 00:00:05,500"))
        XCTAssertEqual(master.review, [], "只改停顿不需要复听")
        try master.sync(lines, clips: clips, leads: old)
        XCTAssertEqual(master.samples.count, 3 * 48_000 + 48_000)

        // 导入母带没换过的句子保留原来的停顿，换成正文成品的句子跟着正文改。
        var imported = try scene()
        XCTAssertTrue(imported.isCurrent(lines, leads: new))
        try imported.sync(lines, clips: clips, leads: old, force: 1)
        XCTAssertFalse(imported.isCurrent(lines, leads: new))
        try imported.sync(lines, clips: clips, leads: new)
        XCTAssertTrue(imported.isCurrent(lines, leads: new))
        XCTAssertEqual(imported.kinds[1], .manual)
        XCTAssertEqual(imported.patches[1]?.count, 12_000 + 48_000 + 48_000)
    }

    /// 回听期间撤销授权，结果不能落地。
    func testAuthorizationIsCheckedAgainAfterListening() async throws {
        let master = try DialogueMaster.assembled(lines, clips: clips)
        var heard = 0
        do {
            _ = try await DialogueProject.review(master, clips: clips, limits: .init(), authorize: { _ in
                if heard == 3 { throw VoiceVaultError.conflict }
            }, transcribe: { _, _ in heard += 1; return "你好" })
            XCTFail("听完最后一句后撤销的授权没有被发现")
        } catch VoiceVaultError.conflict {}
        XCTAssertEqual(heard, 3)
    }

    func testAuthorizationIsCheckedAgainBeforePublishing() throws {
        let tmp = try TempDir("aw-dialogue-auth")
        let folder = tmp.url.appending(path: "对白")
        var checks = 0
        XCTAssertThrowsError(try DialogueProject.export(scene(), to: folder, authorize: { _ in
            checks += 1
            if checks == 2 { throw VoiceVaultError.conflict }
        }))
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: tmp.url.path), [])
    }
}
