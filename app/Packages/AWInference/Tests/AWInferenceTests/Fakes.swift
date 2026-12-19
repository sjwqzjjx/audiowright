// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import AWInferenceProtocol
import AWWorkerProtocol
@testable import AWInference

/// 假合成器：每个字符产出 samplesPerChar 个采样；每 10 ms 检查一次取消。
/// 文本含 FAIL 抛错，含 SLOW 时延时乘以 50。
struct FakeSynthesizer: SpeechSynthesizer {
    struct Failure: Error, CustomStringConvertible {
        var description: String { "假合成器按要求失败" }
    }

    var sampleRate: Int = 24000
    var delay: Duration = .milliseconds(10)
    var samplesPerChar: Int = 240

    func synthesize(_ job: WorkerJob) async throws -> [Float] {
        if job.text.contains("FAIL") { throw Failure() }
        let total = job.text.contains("SLOW") ? delay * 50 : delay
        let tick = Duration.milliseconds(10)
        var waited = Duration.zero
        while waited < total {
            try Task.checkCancellation()
            try await Task.sleep(for: tick)
            waited += tick
        }
        try Task.checkCancellation()
        return [Float](repeating: 0.25, count: job.text.count * samplesPerChar)
    }
}

/// 测试用的输入管道：往 stream 里喂字节。
struct MessagePipe: Sendable {
    let stream: AsyncStream<Data>
    private let continuation: AsyncStream<Data>.Continuation

    init() {
        (stream, continuation) = AsyncStream<Data>.makeStream()
    }

    func send(_ message: SchedulerToWorker) throws {
        continuation.yield(try FrameCodec.encode(message))
    }

    func sendRaw(_ data: Data) { continuation.yield(data) }
    func finish() { continuation.finish() }
}

/// 收集输出帧。用锁而不是 actor：输出回调是同步的，要保证帧顺序。
final class OutputCollector: @unchecked Sendable {
    private let lock = NSLock()
    private var decoder = FrameDecoder()
    private var frames: [Frame] = []

    var sink: @Sendable (Data) -> Void {
        { [self] data in
            lock.lock(); defer { lock.unlock() }
            if let new = try? decoder.append(data) { frames.append(contentsOf: new) }
        }
    }

    var received: [Frame] {
        lock.lock(); defer { lock.unlock() }
        return frames
    }

    var messages: [WorkerToScheduler] {
        received.compactMap { try? FrameCodec.decode(WorkerToScheduler.self, from: $0) }
    }

    /// 等到出现满足条件的消息，返回它和它的帧；超时返回 nil。
    func wait(timeout: Duration = .seconds(2),
              where match: @Sendable (WorkerToScheduler) -> Bool) async -> (WorkerToScheduler, Frame)? {
        let deadline = ContinuousClock.now + timeout
        while ContinuousClock.now < deadline {
            for frame in received {
                if let m = try? FrameCodec.decode(WorkerToScheduler.self, from: frame), match(m) { return (m, frame) }
            }
            try? await Task.sleep(for: .milliseconds(5))
        }
        return nil
    }
}

/// 在临时目录造 HF 缓存结构的模型仓库（ModelCatalogTests、SchedulerDispatchTests 共用）。
enum TestModels {
    static let configJSON = #"{"talker_config":{"spk_id":{"vivian":1,"Ryan":2},"codec_language_id":{"chinese":1,"english":2}}}"#

    static func makeRoot() throws -> URL {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent("aw-cat-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        return root
    }

    /// 造一个 HF 缓存仓库；snapshots 里 (名称, 是否有 config, 修改时间偏移秒)。
    @discardableResult
    static func install(_ id: ModelID, in root: URL, snapshots: [(String, Bool, TimeInterval)] = [("a", true, 0)],
                        incomplete: Bool = false) throws -> URL {
        let fm = FileManager.default
        let repo = root.appendingPathComponent("models--" + id.huggingFaceRepo.replacingOccurrences(of: "/", with: "--"))
        for (name, hasConfig, offset) in snapshots {
            let dir = repo.appendingPathComponent("snapshots/\(name)")
            try fm.createDirectory(at: dir, withIntermediateDirectories: true)
            if hasConfig { try Data(configJSON.utf8).write(to: dir.appendingPathComponent("config.json")) }
            try fm.setAttributes([.modificationDate: Date(timeIntervalSince1970: 1_000_000 + offset)], ofItemAtPath: dir.path)
        }
        let blobs = repo.appendingPathComponent("blobs")
        try fm.createDirectory(at: blobs, withIntermediateDirectories: true)
        if incomplete { try Data().write(to: blobs.appendingPathComponent("abc.incomplete")) }
        return repo
    }

    /// 造一个 LLM 模型的 HF 缓存仓库（config.json 只要存在即可）。
    @discardableResult
    static func installLlm(_ id: LlmModelID, in root: URL, incomplete: Bool = false) throws -> URL {
        let fm = FileManager.default
        let repo = root.appendingPathComponent("models--" + id.huggingFaceRepo.replacingOccurrences(of: "/", with: "--"))
        let dir = repo.appendingPathComponent("snapshots/s1")
        try fm.createDirectory(at: dir, withIntermediateDirectories: true)
        try Data(#"{"model_type":"qwen3"}"#.utf8).write(to: dir.appendingPathComponent("config.json"))
        let blobs = repo.appendingPathComponent("blobs")
        try fm.createDirectory(at: blobs, withIntermediateDirectories: true)
        if incomplete { try Data().write(to: blobs.appendingPathComponent("x.incomplete")) }
        return repo
    }
}

/// 可等待的共享值：每次 update 后唤醒条件已满足的等待者；等待有超时（不轮询）。
final class Observed<Value: Sendable>: @unchecked Sendable {
    private struct Waiter {
        let predicate: @Sendable (Value) -> Bool
        let continuation: CheckedContinuation<Bool, Never>
    }

    private let lock = NSLock()
    private var value: Value
    private var waiters: [UUID: Waiter] = [:]
    private var expired: Set<UUID> = []

    init(_ value: Value) { self.value = value }

    var current: Value { lock.withLock { value } }

    func update(_ change: (inout Value) -> Void) {
        let ready: [CheckedContinuation<Bool, Never>] = lock.withLock {
            change(&value)
            let done = waiters.filter { $0.value.predicate(value) }
            for key in done.keys { waiters[key] = nil }
            return done.values.map(\.continuation)
        }
        ready.forEach { $0.resume(returning: true) }
    }

    /// 条件满足返回 true；超时返回 false。
    func wait(timeout: Duration = .seconds(2), until predicate: @escaping @Sendable (Value) -> Bool) async -> Bool {
        let id = UUID()
        let timer = Task { [self] in
            try? await Task.sleep(for: timeout)
            expire(id)
        }
        defer { timer.cancel() }
        return await withCheckedContinuation { continuation in
            let immediate: Bool? = lock.withLock {
                if predicate(value) { return true }
                if expired.contains(id) { return false }
                waiters[id] = Waiter(predicate: predicate, continuation: continuation)
                return nil
            }
            if let immediate { continuation.resume(returning: immediate) }
        }
    }

    private func expire(_ id: UUID) {
        let waiter: Waiter? = lock.withLock {
            expired.insert(id)
            return waiters.removeValue(forKey: id)
        }
        waiter?.continuation.resume(returning: false)
    }
}

/// 内存里的假工作进程：记录收到的消息和 terminate 次数，测试手动发事件。
final class FakeWorker: WorkerHandle, @unchecked Sendable {
    let pid: Int32
    let events: AsyncStream<WorkerEvent>
    private let continuation: AsyncStream<WorkerEvent>.Continuation
    let received = Observed<[SchedulerToWorker]>([])
    private let terminations = Observed<Int>(0)
    private let exitedFlag = Observed<Bool>(false)

    /// 为 true 时 terminate 只记次数、不发 exited，由测试调用 finishExit() 决定进程何时真正退出
    /// （模拟 SIGKILL 之后进程还要一会儿才消失、内存还没释放）。
    private let deferExit: Bool

    /// 已经发出 exited（terminate 或 crash）。
    var hasExited: Bool { exitedFlag.current }

    init(pid: Int32, deferExit: Bool = false) {
        self.pid = pid
        self.deferExit = deferExit
        (events, continuation) = AsyncStream<WorkerEvent>.makeStream()
    }

    var messages: [SchedulerToWorker] { received.current }
    var terminateCount: Int { terminations.current }

    var synthesizedIDs: [String] {
        messages.compactMap { if case .synthesize(let job) = $0 { job.id } else { nil } }
    }

    func send(_ message: SchedulerToWorker) {
        received.update { $0.append(message) }
    }

    func terminate() {
        terminations.update { $0 += 1 }
        if !deferExit { finishExit() }
    }

    /// 发出 exited（deferExit 时由测试调用；重复调用无效）。
    func finishExit(status: Int32 = 9) {
        var first = false
        exitedFlag.update { if !$0 { $0 = true; first = true } }
        guard first else { return }
        continuation.yield(.exited(status: status))
        continuation.finish()
    }

    /// 等到收到第 count 条 synthesize。
    func waitForSynthesize(count: Int) async -> Bool {
        await received.wait { messages in
            messages.filter { if case .synthesize = $0 { true } else { false } }.count >= count
        }
    }

    /// 等到收到第一条消息（启动后调度者发的 load），返回它。
    func waitForLoad() async -> SchedulerToWorker? {
        _ = await received.wait { !$0.isEmpty }
        return messages.first
    }

    func waitForTermination() async -> Bool {
        await terminations.wait { $0 >= 1 }
    }

    func emitReady(voices: [String] = ["ryan", "vivian"], languages: [String] = ["chinese", "english"]) {
        continuation.yield(.message(.ready(voices: voices, languages: languages, sampleRate: 24000), payload: Data()))
    }

    func emitLoadFailed(_ message: String = "假加载失败") {
        continuation.yield(.message(.loadFailed(message: message), payload: Data()))
    }

    func emitResult(for id: String, pcm: Data = Data([1, 2, 3, 4]), peakMB: Int = 1234,
                    model: ModelID = .qwen3CustomVoice0_6B) {
        let metadata = SynthesisMetadata(sampleRate: 24000, modelID: model, audioSeconds: 1,
                                         generationSeconds: 0.5, workerPeakMemoryMB: peakMB)
        continuation.yield(.message(.result(id: id, metadata: metadata), payload: pcm))
    }

    func emitFailed(for id: String, error: InferenceError = InferenceError(.synthesisFailed, "假合成失败")) {
        continuation.yield(.message(.failed(id: id, error: error), payload: Data()))
    }

    var completeIDs: [String] {
        messages.compactMap { if case .complete(let job) = $0 { job.id } else { nil } }
    }

    /// 等到收到第 count 条 complete。
    func waitForComplete(count: Int) async -> Bool {
        await received.wait { messages in
            messages.filter { if case .complete = $0 { true } else { false } }.count >= count
        }
    }

    func emitCompleted(for id: String, text: String = #"{"ok":true}"#, model: LlmModelID = .qwen3_1_7B,
                       peakMB: Int = 2100) {
        let metadata = LlmMetadata(modelID: model, promptTokens: 5, outputTokens: 4, generationSeconds: 0.2,
                                   workerPeakMemoryMB: peakMB)
        continuation.yield(.message(.completed(id: id, metadata: metadata), payload: Data(text.utf8)))
    }

    func crash(status: Int32 = 1) { finishExit(status: status) }
}

/// 跨启动器的启动记录：每次启动时记下当时还活着的（未退出的）其他进程的种类。
final class LaunchLog: @unchecked Sendable {
    struct Entry: Sendable {
        let kind: String
        let aliveKinds: [String]
    }

    private let lock = NSLock()
    private var workers: [(kind: String, worker: FakeWorker)] = []
    private var log: [Entry] = []

    var entries: [Entry] { lock.withLock { log } }

    func record(kind: String, worker: FakeWorker) {
        lock.withLock {
            let alive = workers.filter { !$0.worker.hasExited }.map(\.kind)
            log.append(Entry(kind: kind, aliveKinds: alive))
            workers.append((kind, worker))
        }
    }

    /// 有某次启动时另一类进程还活着。
    var hasOverlap: Bool { entries.contains { entry in entry.aliveKinds.contains { $0 != entry.kind } } }
}

/// 假启动器：每次 launch 造一个 FakeWorker，记在 launched 里。可以让接下来几次启动抛错。
final class FakeLauncher: WorkerLauncher, @unchecked Sendable {
    struct LaunchFailure: Error, CustomStringConvertible {
        var description: String { "假启动失败" }
    }

    private let workers = Observed<[FakeWorker]>([])
    private let failures = Observed<Int>(0)
    private let aliveSnapshots = Observed<[[FakeWorker]]>([])
    private let kind: String
    private let log: LaunchLog?
    private let pidBase: Int32

    private let deferExit: Bool

    init(kind: String = "tts", log: LaunchLog? = nil, pidBase: Int32 = 1000, deferExit: Bool = false) {
        self.kind = kind
        self.log = log
        self.pidBase = pidBase
        self.deferExit = deferExit
    }

    var launched: [FakeWorker] { workers.current }

    /// 第 i 次成功启动时，之前启动、还没退出的进程。
    var aliveAtLaunch: [[FakeWorker]] { aliveSnapshots.current }

    /// 接下来 count 次 launch 抛错（不计入 launched）。
    func failNext(_ count: Int) { failures.update { $0 = count } }

    func launch() throws -> any WorkerHandle {
        var shouldFail = false
        failures.update { remaining in
            if remaining > 0 { remaining -= 1; shouldFail = true }
        }
        if shouldFail { throw LaunchFailure() }
        let alive = workers.current.filter { !$0.hasExited }
        aliveSnapshots.update { $0.append(alive) }
        let worker = FakeWorker(pid: pidBase + Int32(workers.current.count), deferExit: deferExit)
        log?.record(kind: kind, worker: worker)
        workers.update { $0.append(worker) }
        return worker
    }

    /// 等到至少启动了 count 个进程，返回当时的列表。
    func waitForLaunches(_ count: Int) async -> [FakeWorker] {
        _ = await workers.wait { $0.count >= count }
        return workers.current
    }
}

/// 可推进的假时钟：now = 创建时刻 + 偏移。
final class FakeClock: @unchecked Sendable {
    private let lock = NSLock()
    private let base = ContinuousClock.now
    private var offset: Duration = .zero

    var now: ContinuousClock.Instant { lock.withLock { base + offset } }

    func advance(_ duration: Duration) { lock.withLock { offset += duration } }
}

/// 记录每个提交得到的结果，用来断言 continuation 恰好恢复一次。
final class OnceRecorder: @unchecked Sendable {
    private let results = Observed<[String: [Result<SynthesisOutput, InferenceError>]]>([:])
    private let lock = NSLock()
    private var tracked: [String] = []

    func track(_ id: String) { lock.withLock { tracked.append(id) } }

    func record(_ id: String, _ result: Result<SynthesisOutput, InferenceError>) {
        results.update { $0[id, default: []].append(result) }
    }

    func hasResult(_ id: String) -> Bool { results.current[id] != nil }

    /// 等到这个请求有结果，返回第一个；超时返回 nil。
    func result(_ id: String) async -> Result<SynthesisOutput, InferenceError>? {
        _ = await results.wait { $0[id] != nil }
        return results.current[id]?.first
    }

    /// 所有提交过的请求都恰好有一个结果（先等全部有结果，超时算失败）。
    func allExactlyOnce() async -> Bool {
        let ids = lock.withLock { tracked }
        _ = await results.wait { current in ids.allSatisfy { current[$0] != nil } }
        let current = results.current
        return ids.allSatisfy { current[$0]?.count == 1 } && Set(current.keys) == Set(ids)
    }
}

/// 假 JSON 生成器：返回 {"echo":<user 的字节数>}；user 含 FAIL 抛普通错误，含 TRUNC 抛 generationFailed，
/// 含 SLOW 时每 10 ms 检查一次取消、共等 2 秒；含 STUBBORN 时忙等 400 ms、不理会取消。
struct FakeJsonGenerator: JsonGenerator {
    struct Failure: Error, CustomStringConvertible {
        var description: String { "假生成器按要求失败" }
    }

    func generate(_ job: LlmJob) async throws -> LlmGeneration {
        if job.user.contains("FAIL") { throw Failure() }
        if job.user.contains("TRUNC") { throw InferenceError(.generationFailed, "输出达到 maxTokens 仍未结束") }
        if job.user.contains("STUBBORN") {
            // 模拟不检查取消的生成：忙等 400 ms，期间不理会 Task 取消
            let deadline = ContinuousClock.now + .milliseconds(400)
            while ContinuousClock.now < deadline { await Task.yield() }
            return LlmGeneration(text: #"{"stubborn":true}"#, promptTokens: 7, outputTokens: 3)
        }
        if job.user.contains("SLOW") {
            for _ in 0..<200 {
                try Task.checkCancellation()
                try await Task.sleep(for: .milliseconds(10))
            }
        }
        return LlmGeneration(text: #"{"echo":\#(job.user.utf8.count)}"#, promptTokens: 7, outputTokens: 3)
    }
}
