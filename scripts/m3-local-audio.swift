// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// 只连接本机已有工作进程。编译、运行和指标口径见 docs/2026-12-22-m3-local-audio.md。

import AVFoundation
import AWCore
import AWInference
import AWInferenceProtocol
import Foundation

private struct Failure: Error {
    let reason: String
    init(_ reason: String) { self.reason = reason }
}

private func elapsed(_ start: ContinuousClock.Instant) -> Double {
    (ContinuousClock.now - start) / .seconds(1)
}

private func log(_ fields: [String: Any]) throws {
    let data = try JSONSerialization.data(withJSONObject: fields, options: .sortedKeys)
    FileHandle.standardOutput.write(data + Data([10]))
}

private let model = ModelID.qwen3CustomVoice0_6B
private let original = "林舟在第十二站等你。"
private let edited = "林州在第二十站等你。"

/// 保留调度者、分帧、子进程和 Rust 渲染器，只省去宿主与 XPC 的往返。
private actor LocalEngine: TtsEngine {
    let scheduler: Scheduler
    private(set) var requests: [TtsRequest] = []

    init(worker: URL, root: URL) async throws {
        let launcher = ProcessWorkerLauncher(executable: worker, environment: ["HF_HUB_OFFLINE": "1"])
        scheduler = Scheduler(launcher: launcher)
        let status = await scheduler.configure(ServiceConfig(modelsRoot: root.path, memoryLimitMB: 4096, maxLanes: 1))
        guard status.configured, status.modelID == model, status.lanes == 1 else {
            throw Failure("未找到本地 0.6B CustomVoice 模型")
        }
    }

    func synthesize(req: TtsRequest) async throws -> TtsAudio {
        guard req.voiceId.hasPrefix("qwen3:") else { throw EngineError.Failed(message: "只允许本地音色") }
        requests.append(req)
        let request = SynthesisRequest(id: UUID().uuidString, text: req.text, voice: String(req.voiceId.dropFirst(6)),
                                       language: req.language, seed: req.seed, instruct: req.instruct)
        let timer = Task {
            while !Task.isCancelled {
                try await Task.sleep(for: .seconds(1))
                await scheduler.tick()
            }
        }
        defer { timer.cancel() }
        switch await scheduler.submit(request) {
        case .success(let output):
            return TtsAudio(sampleRate: UInt32(output.metadata.sampleRate), modelId: output.metadata.modelID.rawValue,
                            pcmF32le: output.pcm)
        case .failure(let error):
            throw EngineError.Failed(message: error.message)
        }
    }

    func stop() async throws {
        await scheduler.memoryPressure(.warning)
        let start = ContinuousClock.now
        while !(await scheduler.status().workers.isEmpty) {
            guard elapsed(start) < 10 else { throw Failure("工作进程未退出") }
            try await Task.sleep(for: .milliseconds(5))
        }
    }
}

private final class Events: CoreEventListener, ImportProgressListener, Sendable {
    let stream: AsyncStream<CoreEvent>
    private let output: AsyncStream<CoreEvent>.Continuation

    init() { (stream, output) = AsyncStream.makeStream() }
    func onProgress(doneChapters: UInt32, totalChapters: UInt32, chars: UInt64) {}
    func onEvent(event: CoreEvent) { output.yield(event) }

    func ready(_ id: Int64) async throws -> Bool {
        for await event in stream {
            switch event {
            case .segmentReady(id, _, _, let cached): return cached
            case .segmentRenderFailed(id, _, let message, false): throw Failure(message)
            default: continue
            }
        }
        throw Failure("未收到就绪事件")
    }
}

private func render(_ project: Project, _ engine: LocalEngine, _ listener: Events) throws -> Renderer {
    try Renderer.start(project: project, engine: engine, listener: listener,
                       config: RendererConfig(concurrency: 1, voiceIdDefault: "qwen3:vivian",
                                              lookahead: 1, modelProfile: model.rawValue))
}

/// 静音启动播放器，等播放头越过第一处绝对值大于 0.001 的采样。不会向扬声器播放有声内容。
private func playback(_ file: URL, since start: ContinuousClock.Instant) async throws -> [String: Any] {
    let source = try AVAudioFile(forReading: file)
    guard source.length > 0, let buffer = AVAudioPCMBuffer(pcmFormat: source.processingFormat,
                                                           frameCapacity: AVAudioFrameCount(source.length)) else {
        throw Failure("空音频")
    }
    try source.read(into: buffer)
    guard let data = buffer.floatChannelData,
          let index = (0..<Int(buffer.frameLength)).first(where: { abs(data[0][$0]) > 0.001 }) else {
        throw Failure("未找到非静音采样")
    }
    let rate = source.processingFormat.sampleRate
    let onset = Double(index) / rate
    let decoded = elapsed(start)
    let player = try AVAudioPlayer(contentsOf: file)
    player.volume = 0
    defer { player.stop() }
    guard player.play() else { throw Failure("播放器无法启动") }
    let play = elapsed(start)
    while player.currentTime <= onset {
        guard player.isPlaying, elapsed(start) < play + onset + 3 else { throw Failure("播放头未推进") }
        try await Task.sleep(for: .milliseconds(2))
    }
    return ["decoded": decoded, "play": play, "cursor": elapsed(start), "onset": onset,
            "duration": Double(source.length) / rate, "rate": rate]
}

private struct Clip {
    let role: String
    let voice: String
    let text: String
    let language: String

    init(_ role: String, _ voice: String, _ text: String, _ language: String = "chinese") {
        self.role = role
        self.voice = voice
        self.text = text
        self.language = language
    }

    func request(seed: UInt64 = 1) -> TtsRequest {
        TtsRequest(text: text, voiceId: "qwen3:" + voice, language: language, seed: seed)
    }
}

private struct Benchmark {
    let root: URL
    let worker: URL
    let out: URL

    func engine() async throws -> LocalEngine { try await LocalEngine(worker: worker, root: root) }

    /// 先生成三句旧版，关闭渲染器后复制整个项目，各轮共享书种子和同一份旧 WAV。
    func template(_ url: URL) async throws -> [Int64] {
        let book = out.appendingPathComponent("小站.txt")
        try "第一章 小站\n夜班车进站了。\n\(original)\n站台上亮着灯。\n"
            .write(to: book, atomically: true, encoding: .utf8)
        let source = try ImportSession.open(path: book.path)
        let events = Events()
        _ = try await source.createProject(dest: url.path, options: ProjectCreateOptions(structure: .flat, language: nil),
                                           listener: events, cancel: CancelToken())
        let project = try Project.open(path: url.path)
        guard let chapter = try project.chapters().first(where: { $0.kind == .body }) else { throw Failure("没有正文") }
        let rows = try project.segments(chapterId: chapter.id, offset: 0, limit: 20).filter { $0.kind == .narration }
        guard rows.count == 3, rows[1].textSpoken == original else { throw Failure("分句或读稿不符：\(rows)") }
        let engine = try await engine()
        let renderer = try render(project, engine, events)
        for row in rows {
            renderer.enqueuePreview(segmentIds: [row.id])
            _ = try await events.ready(row.id)
        }
        await renderer.shutdown()
        try await engine.stop()
        return rows.map(\.id)
    }

    func edits() async throws {
        let templateURL = out.appendingPathComponent("原版.awproj")
        let ids = try await template(templateURL)
        let id = ids[1]
        for round in 1...5 {
            for warm in round.isMultiple(of: 2) ? [true, false] : [false, true] {
                let mode = warm ? "warm" : "cold"
                let dest = out.appendingPathComponent("\(mode)-\(round).awproj")
                try FileManager.default.copyItem(at: templateURL, to: dest)
                let project = try Project.open(path: dest.path)
                let events = Events()
                let engine = try await engine()
                let renderer = try render(project, engine, events)
                if warm { _ = try await engine.synthesize(req: Clip("旁白", "vivian", original).request()) }
                let neighbors = try [ids[0], ids[2]].map { try project.segmentAudioPath(segmentId: $0) }
                let old = try project.segmentAudioPath(segmentId: id)
                guard old != nil, neighbors.allSatisfy({ $0 != nil }) else { throw Failure("旧版不完整") }
                var fresh: String?
                for (step, text) in [(mode, edited), ("return", original), ("hit", edited)] {
                    let before = await engine.requests.count
                    let start = ContinuousClock.now
                    try project.setSpokenText(id: id, text: text)
                    renderer.enqueuePreview(segmentIds: [id])
                    let cached = try await events.ready(id)
                    let ready = elapsed(start)
                    guard let path = try project.segmentAudioPath(segmentId: id) else { throw Failure("缺少成品") }
                    let file = URL(fileURLWithPath: path)
                    var fields = try await playback(file, since: start)
                    let calls = await engine.requests
                    let delta = calls.count - before
                    if step == mode {
                        guard !cached, delta == 1, old != path, calls.last?.text == edited else { throw Failure("新合成异常") }
                        fresh = path
                        fields["seed"] = String(calls.last!.seed)
                        if round == 1 && !warm { try FileManager.default.copyItem(at: file, to: out.appendingPathComponent("edit.wav")) }
                    } else {
                        guard cached, delta == 0, path == (step == "return" ? old : fresh) else {
                            throw Failure("未命中预期的旧音频")
                        }
                    }
                    guard try [ids[0], ids[2]].map({ try project.segmentAudioPath(segmentId: $0) }) == neighbors else {
                        throw Failure("相邻句意外失效")
                    }
                    fields.merge(["test": step, "round": round, "mode": mode, "ready": ready, "calls": delta,
                                  "cached": cached, "file": file.lastPathComponent]) { _, new in new }
                    try log(fields)
                }
                await renderer.shutdown()
                try await engine.stop()
            }
        }
    }
}


private let scenes: [[Clip]] = [
    [
        Clip("旁白", "vivian", "云层散开，南天门外亮起了一盏青灯。"),
        Clip("玉帝", "uncle_fu", "千里眼，你看清山下那艘船了吗？"),
        Clip("千里眼", "dylan", "看清了，船头还站着两个穿白衣的人。"),
        Clip("玉帝", "uncle_fu", "先别惊动他们，看看船往哪里去。"),
        Clip("千里眼", "dylan", "陛下，那船已经转向东边的渡口了。")
    ],
    [
        Clip("旁白", "ryan", "The last train left the station just before the rain began.", "english"),
        Clip("Kitty", "vivian", "Lydia, did you leave the blue umbrella on the train?", "english"),
        Clip("Lydia", "serena", "No, I put it beside the ticket window this morning.", "english"),
        Clip("Kitty", "vivian", "Then we should go back before they close the doors.", "english"),
        Clip("Lydia", "serena", "Wait here, Kitty. I can see it from the steps.", "english")
    ]
]

/// 与 VoicePreview 一致的 IEEE Float32 单声道 WAV。
private func wav(_ pcm: Data, _ rate: UInt32) -> Data {
    var data = Data()
    func put<T: FixedWidthInteger>(_ value: T) {
        withUnsafeBytes(of: value.littleEndian) { data.append(contentsOf: $0) }
    }
    data.append(contentsOf: "RIFF".utf8)
    put(UInt32(36 + pcm.count))
    data.append(contentsOf: "WAVEfmt ".utf8)
    put(UInt32(16))
    put(UInt16(3))
    put(UInt16(1))
    put(rate)
    put(rate * 4)
    put(UInt16(4))
    put(UInt16(32))
    data.append(contentsOf: "data".utf8)
    put(UInt32(pcm.count))
    data.append(pcm)
    return data
}

/// 只排队 PCM，轮到该句时才创建静音播放器。用完成回调确认逐句播完。
@MainActor private final class SceneQueue: NSObject, AVAudioPlayerDelegate {
    private var player: AVAudioPlayer?
    private var parts: [Data] = []
    private var ends: [Double] = []
    private var plays: [Double] = []
    private var finishes: [Double] = []
    private var failure: Error?
    private var observer: Task<Void, Never>?
    private var onset = 0.0
    private var cursor: Double?
    private let start = ContinuousClock.now

    private func playNext() throws {
        guard player == nil, plays.count < parts.count else { return }
        let pcm = parts[plays.count]
        let next = try AVAudioPlayer(data: wav(pcm, 24_000))
        next.volume = 0
        next.delegate = self
        player = next
        guard next.play() else { throw Failure("逐句播放无法启动") }
        plays.append(elapsed(start))
        if plays.count == 1 {
            guard let index = pcm.withUnsafeBytes({ bytes in
                bytes.bindMemory(to: Float.self).firstIndex { abs($0) > 0.001 }
            }) else { throw Failure("首句无有效采样") }
            onset = Double(index) / 24_000
            // 观察播放头的同时继续合成，不能等到首声才请求第二句。
            observer = Task {
                while !Task.isCancelled && self.player === next {
                    if next.currentTime > onset {
                        cursor = elapsed(start)
                        return
                    }
                    try? await Task.sleep(for: .milliseconds(2))
                }
            }
        }
    }

    nonisolated func audioPlayerDidFinishPlaying(_ player: AVAudioPlayer, successfully flag: Bool) {
        let id = ObjectIdentifier(player)
        let finish = ContinuousClock.now
        Task { @MainActor in
            guard let active = self.player, ObjectIdentifier(active) == id else { return }
            self.player = nil
            guard flag else { failure = Failure("播放中断"); return }
            finishes.append((finish - start) / .seconds(1))
            do { try playNext() } catch { failure = error }
        }
    }

    func run(_ lines: [Clip], engine: LocalEngine, url: URL, round: Int, warm: Bool, preheat: Double) async throws {
        defer {
            observer?.cancel()
            player?.stop()
            player = nil
        }
        for line in lines {
            let audio = try await engine.synthesize(req: line.request())
            try Task.checkCancellation()
            if let failure { throw failure }
            guard audio.sampleRate == 24_000, !audio.pcmF32le.isEmpty, audio.pcmF32le.count % 4 == 0 else {
                throw Failure("音频格式异常")
            }
            parts.append(audio.pcmF32le)
            ends.append(elapsed(start))
            try playNext()
        }
        let durations = parts.map { Double($0.count) / 96_000 }
        let duration = durations.reduce(0, +)
        while finishes.count < lines.count {
            if let failure { throw failure }
            guard elapsed(start) < ends.last! + duration + 5 else { throw Failure("等待播放结束超时") }
            try await Task.sleep(for: .milliseconds(10))
        }
        let calls = await engine.requests.count
        guard let cursor, plays.count == lines.count, calls == lines.count + (warm ? 1 : 0) else {
            throw Failure("首声或逐句记录不完整")
        }
        // 负余量表示前句结束时后句尚未入队。交接时间另计，含创建播放器。
        let margins = zip(finishes, ends.dropFirst()).map { $0 - $1 }
        let handoffs = zip(plays.dropFirst(), finishes).map { $0 - $1 }
        try wav(parts.reduce(into: Data()) { $0.append($1) }, 24_000).write(to: url)
        try log(["test": "queue", "round": round, "mode": warm ? "preheat" : "serial",
                 "lang": lines[0].language, "preheat": preheat, "calls": calls, "ends": ends,
                 "play": plays[0], "plays": plays, "finishes": finishes, "cursor": cursor, "onset": onset,
                 "duration": duration, "durations": durations, "margins": margins, "handoffs": handoffs,
                 "starvations": margins.filter { $0 < 0 }.count, "starved": margins.reduce(0) { $0 + max(0, -$1) }])
    }
}

private extension Benchmark {
    func queuedAudition(_ lines: [Clip], round: Int, warm: Bool) async throws {
        let engine = try await engine()
        let mode = warm ? "preheat" : "serial"
        let url = out.appendingPathComponent("\(lines[0].language)-\(round)-\(mode).wav")
        do {
            let begin = ContinuousClock.now
            if warm { _ = try await engine.synthesize(req: lines[0].request(seed: 7)) }
            let preheat = warm ? elapsed(begin) : 0
            try await SceneQueue().run(lines, engine: engine, url: url, round: round, warm: warm, preheat: preheat)
        } catch {
            try? await engine.stop()
            throw error
        }
        try await engine.stop()
    }

    func audition(_ lines: [Clip], round: Int, warm: Bool) async throws {
        let engine = try await engine()
        let lang = lines[0].language
        let mode = warm ? "preheat" : "serial"
        let begin = ContinuousClock.now
        if warm {
            // 只让已知旁白占用选角期间的预热窗口，不生成未经确认的对白。
            _ = try await engine.synthesize(req: lines[0].request(seed: 7))
        }
        let preheat = warm ? elapsed(begin) : 0
        var pcm = Data()
        var ends: [Double] = []
        var parts: [Data] = []
        let start = ContinuousClock.now
        for clip in lines {
            let audio = try await engine.synthesize(req: clip.request())
            guard audio.sampleRate == 24_000, !audio.pcmF32le.isEmpty else { throw Failure("音频格式异常") }
            pcm.append(audio.pcmF32le)
            parts.append(audio.pcmF32le)
            ends.append(elapsed(start))
        }
        let assembled = elapsed(start)
        let url = out.appendingPathComponent("\(lang)-\(round)-\(mode).wav")
        try wav(pcm, 24_000).write(to: url)
        var fields = try await playback(url, since: start)
        fields.merge(["test": "scene", "round": round, "mode": mode, "lang": lang, "preheat": preheat,
                      "assembled": assembled, "ends": ends, "calls": await engine.requests.count,
                      "durations": parts.map { Double($0.count) / 96_000 }]) { _, new in new }
        try log(fields)
        if round == 1 && !warm {
            for (index, part) in parts.enumerated() {
                try wav(part, 24_000).write(to: out.appendingPathComponent("\(lang)-\(index).wav"))
            }
        }
        try await engine.stop()
    }

    func readback() async throws {
        var inputs: [(String, Clip)] = [("edit", Clip("旁白", "vivian", edited))]
        for scene in scenes {
            for (i, line) in scene.enumerated() { inputs.append(("\(line.language)-\(i)", line)) }
        }
        let names = ["千里眼", "玉帝", "林州", "Kitty", "Lydia"]
        let start = ContinuousClock.now
        let session = try ReadbackSession(executable: worker, modelsRoot: root)
        for (key, line) in inputs {
            let since = key == "edit" ? start : ContinuousClock.now
            let url = out.appendingPathComponent(key + ".wav")
            let text = try await session.transcribe(audio: url, language: line.language)
            let wall = elapsed(since)
            let diff = ReadbackComparison(spoken: line.text, transcript: text, properNames: names)
            let issues = try JSONSerialization.jsonObject(with: JSONEncoder().encode(diff.issues))
            try log(["test": "asr", "id": key, "seconds": wall, "speaker": line.role, "voice": line.voice,
                     "text": line.text, "transcript": text, "edits": diff.edits, "units": diff.units, "issues": issues])
        }
        await session.close()
    }
}

@main private enum Main {
    static func main() async throws {
        let args = CommandLine.arguments
        guard args.count == 4 || args.count == 5 else {
            throw Failure("参数：worker 模型目录 新建输出目录 [--edits | --queue | 已有改句 WAV]")
        }
        let bench = Benchmark(root: URL(fileURLWithPath: args[2]), worker: URL(fileURLWithPath: args[1]),
                              out: URL(fileURLWithPath: args[3]))
        try FileManager.default.createDirectory(at: bench.out, withIntermediateDirectories: false)
        let queue = args.count == 5 && args[4] == "--queue"
        if args.count == 5 && args[4] != "--edits" && !queue {
            try FileManager.default.copyItem(at: URL(fileURLWithPath: args[4]),
                                             to: bench.out.appendingPathComponent("edit.wav"))
        } else if !queue {
            try await bench.edits()
            if args.count == 5 { return }
        }
        for round in 1...3 {
            for (index, scene) in scenes.enumerated() {
                for warm in (round + index).isMultiple(of: 2) ? [true, false] : [false, true] {
                    if queue {
                        try await bench.queuedAudition(scene, round: round, warm: warm)
                    } else {
                        try await bench.audition(scene, round: round, warm: warm)
                    }
                }
            }
        }
        if !queue { try await bench.readback() }
    }
}
