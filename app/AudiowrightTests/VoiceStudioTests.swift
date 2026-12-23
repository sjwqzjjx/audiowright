// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import AWInference
import AWInferenceProtocol
import XCTest
@testable import Audiowright

@MainActor
final class VoiceStudioTests: XCTestCase {
    func testCloneUsesExactSnapshotAndRejectsRevocation() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let vault = VoiceVault(root: root)
        let pcm = [Float](repeating: 0.2, count: 96_000).withUnsafeBytes { Data($0) }
        let record = try vault.save(name: "小林", language: "zh", source: "样音", original: pcm,
                                    pcm: pcm, transcript: "雨后的清晨。", consent: .designed(prompt: "沉稳", model: "测试"))
        let req = TtsRequest(text: "你好", voiceId: record.id, language: "zh", seed: 1, instruct: "不支持")
        let clone = try XpcTtsEngine.request(from: req, id: "c", vault: vault)
        XCTAssertEqual(clone.referencePCM, pcm)
        XCTAssertEqual(clone.referenceText, record.transcript)
        XCTAssertNil(clone.instruct)
        XCTAssertNil(clone.model)
        try vault.revoke(record.id)
        XCTAssertThrowsError(try XpcTtsEngine.request(from: req, id: "c", vault: vault))
        XCTAssertEqual(VoiceCatalog.option(record.id).id, record.id)
    }

    func testStudioDesignRetainsCandidatePromptAndRequiresReview() throws {
        let draft = VoiceDraft()
        let candidate = VoiceSample(prompt: "年轻、温暖", text: "走在路上", language: "zh", pcm: Data([0, 0, 0, 63]))
        draft.choose(candidate)
        XCTAssertEqual(draft.transcript, candidate.text)
        XCTAssertFalse(draft.reviewed)
        draft.prompt = "另一种描述"
        XCTAssertEqual(draft.consent, .designed(prompt: candidate.prompt, model: ModelID.voiceDesign17B.rawValue))
        draft.clearReference()
        XCTAssertNil(draft.consent)
        XCTAssertNil(draft.audio)
    }

    /// 录满自动停止的录音会比上限略长，仍要能用。
    func testRecordingAtTheLimitIsAccepted() async throws {
        let url = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".wav")
        defer { try? FileManager.default.removeItem(at: url) }
        func write(_ seconds: Double) throws {
            let pcm = [Float](repeating: 0.2, count: Int(seconds * 24_000)).withUnsafeBytes { Data($0) }
            try WAV.float32(pcm, sampleRate: 24_000).write(to: url)
        }
        try write(120.4)
        let decoded = try await VoiceCapture.decode(url)
        XCTAssertEqual(decoded.count, 120 * 48_000 * 4)
        try write(125)
        do { _ = try await VoiceCapture.decode(url); XCTFail("过长的录音应拒绝") } catch {}
    }

    func testReachingTheLimitIsShown() {
        let recorder = VoiceRecorder()
        recorder.stoppedByItself()
        XCTAssertFalse(recorder.reachedLimit)
        recorder.start(.statement)
        XCTAssertTrue(recorder.status.contains("30"))
        recorder.stoppedByItself()
        XCTAssertTrue(recorder.reachedLimit)
        XCTAssertTrue(recorder.status.contains("录满"))
        _ = recorder.finish()
        XCTAssertFalse(recorder.reachedLimit)
    }

    func testStaleRecordingsAreRemovedButOwnAreKept() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let mine = VoiceTemporary(root: root)
        let own = try mine.file("wav")
        try Data([1]).write(to: own)
        let old = ["999999-旧", "\(getpid())-上次同号", "1-别的程序"].map { root.appendingPathComponent($0) }
        for url in old { try FileManager.default.createDirectory(at: url, withIntermediateDirectories: false) }
        mine.cleanStale()
        XCTAssertTrue(FileManager.default.fileExists(atPath: own.path))
        for url in old { XCTAssertFalse(FileManager.default.fileExists(atPath: url.path), url.lastPathComponent) }
        let mode = try FileManager.default.attributesOfItem(atPath: own.deletingLastPathComponent().path)[.posixPermissions]
        XCTAssertEqual(mode as? Int, 0o700)
    }

    private func makeStudio(_ tmp: TempDir) -> VoiceStudio {
        let suite = "aw-studio-\(UUID().uuidString)"
        let settings = AppSettings(defaults: UserDefaults(suiteName: suite)!, persist: false)
        let recents = RecentProjectsStore(fileURL: tmp.url.appendingPathComponent("recents.json"))
        return VoiceStudio(AppModel(settings: settings, recents: recents, client: nil,
                                    configBox: ServiceConfigBox(settings.serviceConfig),
                                    makeEngine: { FakeEngine(delay: .zero) }))
    }

    /// 操作卡住时停止要立即放开界面；旧操作迟到的结果不能影响下一次操作。
    func testStopFreesStudioWhileWorkIsStuck() async throws {
        let tmp = try TempDir("aw-studio")
        defer { withExtendedLifetime(tmp) {} }
        let studio = makeStudio(tmp)
        let gate = AsyncStream<Void>.makeStream()
        studio.run("卡住") {
            await Task.detached { for await _ in gate.stream {} }.value
            throw StudioFailure("迟到的错误")
        }
        try await Task.sleep(for: .milliseconds(30))
        XCTAssertTrue(studio.busy)
        studio.stop()
        XCTAssertFalse(studio.busy)
        studio.run("下一次") { try await Task.sleep(for: .seconds(30)) }
        gate.continuation.finish()
        try await Task.sleep(for: .milliseconds(80))
        XCTAssertEqual(studio.progress, "下一次")
        XCTAssertNil(studio.message)
        studio.stop()
    }

    /// 离开声音库页面：录音处理做完再停，其他操作照常取消。
    func testLeavingPageKeepsRecordingWork() async throws {
        let tmp = try TempDir("aw-studio")
        defer { withExtendedLifetime(tmp) {} }
        let studio = makeStudio(tmp)
        studio.run("正在处理录音…", keepsRunning: true) { try await Task.sleep(for: .seconds(30)) }
        studio.leave()
        XCTAssertTrue(studio.busy)
        studio.stop()
        XCTAssertFalse(studio.busy, "用户点取消仍然有效")
        studio.run("读取声音库…") { try await Task.sleep(for: .seconds(30)) }
        studio.leave()
        XCTAssertFalse(studio.busy)
    }

    /// 写入声音库不打断：窗口关掉后在后台做完。
    func testStopDoesNotInterruptWrites() async throws {
        let tmp = try TempDir("aw-studio")
        defer { withExtendedLifetime(tmp) {} }
        let studio = makeStudio(tmp)
        let done = expectation(description: "写入完成")
        studio.run("写入", cancellable: false) {
            try await Task.sleep(for: .milliseconds(60))
            done.fulfill()
        }
        await Task.yield()
        studio.stop()
        await fulfillment(of: [done], timeout: 2)
    }

    func testDecodingLocalReferencePreservesDuration() async throws {
        let pcm = [Float](repeating: 0.2, count: 96_000).withUnsafeBytes { Data($0) }
        let data = WAV.float32(pcm, sampleRate: 24_000)
        let url = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + ".wav")
        defer { try? FileManager.default.removeItem(at: url) }
        try data.write(to: url)
        let decoded = try await VoiceCapture.decode(url)
        XCTAssertEqual(decoded.count / 4, 192_000, accuracy: 100)
    }
}

extension VoiceStudioTests {
    func testLocalDesignCleanupRecognitionAndClone() async throws {
        let path = try LiveService.requireModels()
        let root = URL(fileURLWithPath: path)
        let catalog = ModelCatalog(root: root)
        guard catalog.speechDetector != nil, catalog.speechFilter != nil,
              catalog.find(.base17B) != nil, catalog.find(.voiceDesign17B) != nil else {
            throw XCTSkip("需要完整本地 M4 模型")
        }
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: false)
        defer { try? FileManager.default.removeItem(at: dir) }
        let client = LiveService.makeClient(modelsRoot: path, limit: MemoryLimitBox(8192), maxLanes: MaxLanesBox(1))
        let prompt = "温暖自然的女声，吐字清晰，语速适中。"
        let input = SynthesisRequest(id: UUID().uuidString, text: VoiceCatalog.sampleText(language: "zh"),
                                     voice: "", language: "chinese", seed: 17, designPrompt: prompt, foreground: true)
        let sample = try await client.synthesize(input)
        XCTAssertEqual(sample.metadata.modelID, .voiceDesign17B)
        _ = try await client.unloadIdleWorkers()
        let file = dir.appendingPathComponent("样音.wav")
        let background = (0..<48_000).map { Float(0.025 * sin(0.038 * Double($0))) }.withUnsafeBytes { Data($0) }
        try WAV.float32(background + sample.pcm + background, sampleRate: 24_000).write(to: file)
        let (original, result) = try await VoiceCapture.process(file, root: root)
        XCTAssertTrue(result.filtered)
        XCTAssertTrue(result.startFrame > 0)
        let text = try await VoiceCapture.transcribe(WAV.float32(result.pcm, sampleRate: 24_000), language: "zh", root: root)
        XCTAssertFalse(text.isEmpty)
        let vault = VoiceVault(root: dir.appendingPathComponent("新声音"))
        let voice = try vault.save(name: "测试", language: "zh", source: "测试样音", original: original,
                                   pcm: result.pcm, transcript: text, consent: .designed(prompt: prompt, model: sample.metadata.modelID.rawValue))
        let engine = XpcTtsEngine(client: client, vault: vault)
        let request = TtsRequest(text: "新的一天开始了。", voiceId: voice.id, language: "zh", seed: 3)
        let clone = try await engine.synthesize(req: request)
        XCTAssertTrue(clone.modelId.hasPrefix(ModelID.base17B.rawValue + "@"))
        XCTAssertGreaterThan(clone.pcmF32le.count, 24_000)
        print("M4-PIPELINE design=\(sample.pcm.count / 4) selected=\(result.pcm.count / 4) filtered=\(result.filtered) asr=\(text.count) clone=\(clone.pcmF32le.count / 4)")
        try vault.revoke(voice.id)
        do { _ = try await engine.synthesize(req: request); XCTFail("撤销后不允许再次合成") }
        catch EngineError.Failed { }
        _ = try await client.unloadIdleWorkers()
    }
}

extension VoiceStudioTests {
    private func trialBook(_ temporary: TempDir) async throws -> (Project, [Int64], [SegmentInfo]) {
        let book = """
        第一章 出发

        “今天有风。”

        “那就走小路。”

        “我来带路。”

        第二章 归来

        “前面是车站。”

        “我们到家了。”

        “一路辛苦了。”
        """
        let url = try await temporary.createProject(book)
        let project = try Project.open(path: url.path)
        _ = try project.setNarrationMode(mode: .multi)
        _ = try project.setDefaultVoiceId(voiceId: VoiceCatalog.defaultID)
        let roles = try ["林舟", "苏晚", "老王"].enumerated().map { i, name in
            try project.addCharacter(name: name, gender: i == 1 ? .female : .male, age: i == 2 ? .elder : .young)
        }
        let lines = try project.chapters().flatMap { try project.segments(chapterId: $0.id, offset: 0, limit: 100) }
            .filter { $0.kind == .dialogue }
        XCTAssertEqual(lines.count, 6)
        for (i, line) in lines.enumerated() {
            _ = try project.setSegmentSpeaker(segmentId: line.id, characterId: roles[i % roles.count])
        }
        return (project, roles, lines)
    }

    func testThreeLeadsTrialIsReadOnlyUntilAppliedThenOneUndo() async throws {
        let tmp = try TempDir("aw-trial")
        defer { withExtendedLifetime(tmp) {} }
        let (project, roles, _) = try await trialBook(tmp)
        _ = try project.setCharacterVoice(characterId: roles[0], voiceId: "qwen3:ryan")
        let voices = voiceCatalog().filter { $0.engine == .local }
        let original = try project.characters()
        let trial = try VoiceTrial.make(project, voices: voices, swapped: true)
        XCTAssertEqual(trial.requests(0).count, 3)
        XCTAssertEqual(trial.requests(1).count, 3)
        XCTAssertEqual(trial.labels.first, "局部交换")
        XCTAssertEqual(trial.plans[0].roles.filter(\.locked).map(\.characterId), [roles[0]])
        let other = try VoiceTrial.make(project, voices: voices, swapped: false, reconsider: [roles[0]])
        XCTAssertFalse(other.plans[0].roles.contains(where: \.locked))
        XCTAssertEqual(try project.characters(), original)
        let change = VoiceSwitch.batch(assignments: other.plans[1].roles.map {
            VoiceSwitchAssignment(characterId: $0.characterId, voiceId: $0.voiceId)
        })
        let plan = try project.previewVoiceSwitch(change: change, voiceIdDefault: VoiceCatalog.defaultID,
                                                  priceMicroYuanPer10kChars: 100_000)
        XCTAssertEqual(plan.chapterIds.count, 2)
        XCTAssertEqual(plan.cloud.segments, 0)
        let revision = try project.acceptVoiceSwitch(plan: plan)
        XCTAssertNotEqual(try project.characters(), original)
        try project.replayEdit(revision: revision, redo: false)
        XCTAssertEqual(try project.characters(), original)
    }

    func testLocalThreeLeadsAcrossTwoChapters() async throws {
        let root = try LiveService.requireModels()
        let tmp = try TempDir("aw-trial-local")
        defer { withExtendedLifetime(tmp) {} }
        let (project, _, lines) = try await trialBook(tmp)
        let trial = try VoiceTrial.make(project, voices: voiceCatalog().filter { $0.engine == .local }, swapped: false)
        let selected = trial.plans[1].roles
        let voices = Dictionary(uniqueKeysWithValues: selected.map { ($0.characterId, $0.voiceId ?? "") })
        XCTAssertEqual(Set(voices.values).count, 3)
        let client = LiveService.makeClient(modelsRoot: root, limit: MemoryLimitBox(4096), maxLanes: MaxLanesBox(1))
        let engine = XpcTtsEngine(client: client, foreground: true)
        var samples = 0
        for line in lines {
            let fresh = try project.segment(id: line.id)
            let role = try XCTUnwrap(fresh.characterId)
            let voice = try XCTUnwrap(voices[role])
            XCTAssertTrue(voice.hasPrefix("qwen3:"))
            let audio = try await engine.synthesize(req: TtsRequest(text: line.textSpoken, voiceId: voice, language: line.lang, seed: 23))
            XCTAssertTrue(audio.modelId.hasPrefix(ModelID.qwen3CustomVoice0_6B.rawValue + "@"))
            samples += audio.pcmF32le.count / 4
        }
        print("M4-TRIAL roles=\(voices.count) lines=\(lines.count) samples=\(samples) adjacent=\(trial.plans[1].adjacentCollisions) sameScene=\(trial.plans[1].sceneCollisions)")
        _ = try await client.unloadIdleWorkers()
    }
}
