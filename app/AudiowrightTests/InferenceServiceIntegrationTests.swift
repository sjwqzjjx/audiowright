// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// 真模型 XPC 集成测试（只在本地跑）：scripts/test-inference.sh 传 TEST_RUNNER_AW_MODELS_DIR，
// 测试宿主里看到的是 AW_MODELS_DIR；没有这个环境变量时全部跳过。

import AWInference
import AWInferenceProtocol
import Darwin
import XCTest
@testable import Audiowright

// MARK: - 共用工具

/// scripts/fixtures/tts-sentences.json 的一项。voice 形如 "Vivian, calm narrator"，逗号前是音色名。
struct FixtureSentence: Decodable {
    let id: String
    let lang: String
    let text: String
    let voice: String

    var voiceName: String {
        String(voice.split(separator: ",").first ?? "").trimmingCharacters(in: .whitespaces).lowercased()
    }

    func request(id requestID: String = UUID().uuidString, seed: UInt64 = 42) -> SynthesisRequest {
        SynthesisRequest(id: requestID, text: text, voice: voiceName, language: lang.lowercased(), seed: seed)
    }
}

/// 可变的内存上限，供 config 闭包读取（reconfigure 前修改）。
final class MemoryLimitBox: @unchecked Sendable {
    private let lock = NSLock()
    private var value: Int

    init(_ value: Int) { self.value = value }

    var limitMB: Int {
        get { lock.withLock { value } }
        set { lock.withLock { value = newValue } }
    }
}

/// 可变的最大通道数，供 config 闭包读取（reconfigure 前修改）。
final class MaxLanesBox: @unchecked Sendable {
    private let lock = NSLock()
    private var stored: Int

    init(_ value: Int) { stored = value }

    var value: Int {
        get { lock.withLock { stored } }
        set { lock.withLock { stored = newValue } }
    }
}

/// 找到、结束本次构建产物里的服务和工作进程；按可执行文件的完整路径精确匹配。
enum LiveService {
    static let smallTierMB = 4096
    static let singleLargeLaneMB = MemoryBudget.playbackReserveMB + MemoryBudget.estimatedPeakMB(.qwen3CustomVoice1_7B)
    static let largeTierMB = 32768

    static var modelsDirectory: String? {
        ProcessInfo.processInfo.environment[InferenceSettings.modelsDirectoryEnvironmentKey].flatMap { $0.isEmpty ? nil : $0 }
    }

    static func requireModels() throws -> String {
        guard let dir = modelsDirectory else {
            throw XCTSkip("未设置 AW_MODELS_DIR（用 scripts/test-inference.sh 运行）")
        }
        return dir
    }

    /// 宿主 App 包内的 InferenceService.xpc。
    private static var serviceBundle: URL {
        Bundle.main.bundleURL.appendingPathComponent("Contents/XPCServices/InferenceService.xpc")
    }

    static var servicePath: String {
        serviceBundle.appendingPathComponent("Contents/MacOS/InferenceService").resolvingSymlinksInPath().path
    }

    static var workerPath: String {
        serviceBundle.appendingPathComponent("Contents/MacOS/aw-tts-worker").resolvingSymlinksInPath().path
    }

    static func pids(executable path: String) -> [pid_t] {
        let capacity = Int(proc_listallpids(nil, 0)) + 64
        var all = [pid_t](repeating: 0, count: capacity)
        let count = Int(proc_listallpids(&all, Int32(capacity * MemoryLayout<pid_t>.size)))
        return all.prefix(max(count, 0)).filter { pid in
            guard pid > 0 else { return false }
            return executablePath(pid) == path
        }
    }

    static func executablePath(_ pid: pid_t) -> String? {
        var buffer = [UInt8](repeating: 0, count: 4 * Int(MAXPATHLEN))
        let length = proc_pidpath(pid, &buffer, UInt32(buffer.count))
        guard length > 0 else { return nil }
        return String(decoding: buffer.prefix(Int(length)), as: UTF8.self)
    }

    static func isAlive(_ pid: pid_t) -> Bool {
        kill(pid, 0) == 0 || errno != ESRCH
    }

    /// 等到所有 pid 都消失；超时返回 false。
    static func waitGone(_ pids: [pid_t], timeout: Duration) async -> Bool {
        let deadline = ContinuousClock.now + timeout
        while ContinuousClock.now < deadline {
            if !pids.contains(where: isAlive) { return true }
            try? await Task.sleep(for: .milliseconds(20))
        }
        return !pids.contains(where: isAlive)
    }

    /// kill -9 本次构建产物的服务和工作进程，并等它们退出。
    static func killLeftovers() async {
        let targets = pids(executable: servicePath) + pids(executable: workerPath)
        for pid in targets { kill(pid, SIGKILL) }
        _ = await waitGone(targets, timeout: .seconds(5))
    }

    static func sentences() throws -> [FixtureSentence] {
        let root = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let data = try Data(contentsOf: root.appendingPathComponent("scripts/fixtures/tts-sentences.json"))
        return try JSONDecoder().decode([FixtureSentence].self, from: data)
    }

    /// maxLanes 为 nil 时不设置，走默认值（2）。
    static func makeClient(modelsRoot: String, limit: MemoryLimitBox, maxLanes: MaxLanesBox? = nil) -> InferenceClient {
        InferenceClient(config: {
            guard let maxLanes else { return ServiceConfig(modelsRoot: modelsRoot, memoryLimitMB: limit.limitMB) }
            return ServiceConfig(modelsRoot: modelsRoot, memoryLimitMB: limit.limitMB, maxLanes: maxLanes.value)
        })
    }

    static func samples(_ pcm: Data) -> [Float] {
        let count = pcm.count / MemoryLayout<Float>.size
        return [Float](unsafeUninitializedCapacity: count) { buffer, initialized in
            pcm.prefix(count * MemoryLayout<Float>.size).withUnsafeBytes { _ = $0.copyBytes(to: buffer) }
            initialized = count
        }
    }

    static func maxAbsDiff(_ a: [Float], _ b: [Float]) -> Float {
        zip(a, b).reduce(0) { max($0, abs($1.0 - $1.1)) }
    }

    static func seconds(_ d: Duration) -> Double {
        Double(d.components.seconds) + Double(d.components.attoseconds) / 1e18
    }
}

// MARK: - 测试

final class InferenceServiceIntegrationTests: XCTestCase {
    private var modelsRoot = ""
    private var sentences: [FixtureSentence] = []

    override func setUp() async throws {
        modelsRoot = try LiveService.requireModels()
        sentences = try LiveService.sentences()
        await LiveService.killLeftovers()
    }

    override func tearDown() async throws {
        await LiveService.killLeftovers()
    }

    private func sentence(_ id: String) throws -> FixtureSentence {
        try XCTUnwrap(sentences.first { $0.id == id }, "fixtures 缺少 \(id)")
    }

    private func smallClient() -> InferenceClient {
        LiveService.makeClient(modelsRoot: modelsRoot, limit: MemoryLimitBox(LiveService.smallTierMB))
    }

    /// 先合成一句短句，让工作进程加载完、进入空闲（之后的长句才是“合成中”而不是“加载中”）。
    private func warmUp(_ client: InferenceClient) async throws -> ServiceStatus {
        _ = try await client.synthesize(try sentence("zh-narr-3").request())
        return try await client.status()
    }

    private func synthesizeAll(_ client: InferenceClient, _ requests: [SynthesisRequest]) async throws -> [SynthesisOutput] {
        try await withThrowingTaskGroup(of: (Int, SynthesisOutput).self) { group in
            for (index, request) in requests.enumerated() {
                group.addTask { (index, try await client.synthesize(request)) }
            }
            var outputs = [SynthesisOutput?](repeating: nil, count: requests.count)
            for try await (index, output) in group { outputs[index] = output }
            return outputs.compactMap { $0 }
        }
    }

    func testEightGigabyteTierUsesSmallModelAndStaysUnder4GB() async throws {
        let client = smallClient()
        let status = try await client.status()
        XCTAssertEqual(status.modelID, .qwen3CustomVoice0_6B)
        XCTAssertEqual(status.lanes, 1)
        XCTAssertEqual(sentences.count, 10)
        XCTAssertTrue(sentences.contains { $0.id == "zh-long" })
        for item in sentences {
            let output = try await client.synthesize(item.request())
            XCTAssertFalse(output.pcm.isEmpty, item.id)
            XCTAssertEqual(output.metadata.modelID, .qwen3CustomVoice0_6B, item.id)
            XCTAssertLessThanOrEqual(output.metadata.workerPeakMemoryMB, LiveService.smallTierMB, item.id)
            print("M1-INFO \(item.id) audio=\(output.metadata.audioSeconds)s peak=\(output.metadata.workerPeakMemoryMB)MB")
        }
    }

    /// 默认配置（32768 MB、不设 maxLanes）：1.7B × 2 通道，吞吐明显高于单通道。
    /// 门槛 1.4 而非实测：实测 2 通道约 1.55×（单通道 4.81 → 2 通道 7.48 音频秒/秒），留出机器波动余量。
    func testLargeTierDefaultsToTwoLanesAndIsFaster() async throws {
        let limit = MemoryLimitBox(LiveService.singleLargeLaneMB)
        let client = LiveService.makeClient(modelsRoot: modelsRoot, limit: limit)
        let batch = Array(sentences.prefix(9)) + Array(sentences.prefix(9))
        XCTAssertEqual(batch.count, 18)

        let single = try await client.status()
        XCTAssertEqual(single.modelID, .qwen3CustomVoice1_7B)
        XCTAssertEqual(single.lanes, 1)
        let (t1, singleOutputs) = try await measureBatch(client, batch, warmCount: 1)

        limit.limitMB = LiveService.largeTierMB
        let two = try await client.reconfigure()
        XCTAssertEqual(two.modelID, .qwen3CustomVoice1_7B)
        XCTAssertEqual(two.lanes, 2)
        let (t2, twoOutputs) = try await measureBatch(client, batch, warmCount: 2)

        let status = try await client.status()
        XCTAssertEqual(status.modelID, .qwen3CustomVoice1_7B)
        XCTAssertEqual(status.lanes, 2)
        XCTAssertEqual(status.workers.count, 2)
        Self.printPhase("x1", singleOutputs, wall: t1)
        Self.printPhase("x2", twoOutputs, wall: t2)
        print(String(format: "M1-METRIC 1.7B x1 18 sentences T1=%.2fs", t1))
        print(String(format: "M1-METRIC 1.7B x2 18 sentences T2=%.2fs speedup=%.2fx", t2, t1 / t2))
        XCTAssertLessThanOrEqual(t2 * 1.4, t1)
    }

    /// 显式 maxLanes=4：32768 MB 下 1.7B × 4 通道。
    /// 门槛 1.5：实测 4 通道约 1.78×（4.81 → 8.56 音频秒/秒），吞吐封顶在 GPU，所以只比 2 通道略快。
    func testMaxLanesFourRunsFourLanesFaster() async throws {
        let limit = MemoryLimitBox(LiveService.singleLargeLaneMB)
        let maxLanes = MaxLanesBox(1)
        let client = LiveService.makeClient(modelsRoot: modelsRoot, limit: limit, maxLanes: maxLanes)
        let batch = Array(sentences.prefix(9)) + Array(sentences.prefix(9))
        XCTAssertEqual(batch.count, 18)

        let single = try await client.status()
        XCTAssertEqual(single.modelID, .qwen3CustomVoice1_7B)
        XCTAssertEqual(single.lanes, 1)
        let (t1, singleOutputs) = try await measureBatch(client, batch, warmCount: 1)

        limit.limitMB = LiveService.largeTierMB
        maxLanes.value = 4
        let four = try await client.reconfigure()
        XCTAssertEqual(four.modelID, .qwen3CustomVoice1_7B)
        XCTAssertEqual(four.lanes, 4)
        let (t4, fourOutputs) = try await measureBatch(client, batch, warmCount: 4)

        let status = try await client.status()
        XCTAssertEqual(status.modelID, .qwen3CustomVoice1_7B)
        XCTAssertEqual(status.lanes, 4)
        XCTAssertEqual(status.workers.count, 4)
        Self.printPhase("x1", singleOutputs, wall: t1)
        Self.printPhase("x4", fourOutputs, wall: t4)
        print(String(format: "M1-METRIC 1.7B x1 18 sentences T1=%.2fs", t1))
        print(String(format: "M1-METRIC 1.7B x4 18 sentences T4=%.2fs speedup=%.2fx", t4, t1 / t4))
        XCTAssertLessThanOrEqual(t4 * 1.5, t1)
    }

    /// 预热 warmCount 条通道后计时整批合成；只算稳态吞吐，不含模型加载。
    private func measureBatch(_ client: InferenceClient, _ batch: [FixtureSentence],
                              warmCount: Int) async throws -> (Double, [SynthesisOutput]) {
        let warm = try sentence("zh-narr-3")
        _ = try await synthesizeAll(client, (0..<warmCount).map { _ in warm.request() })
        var outputs: [SynthesisOutput] = []
        let elapsed = try await ContinuousClock().measure {
            outputs = try await synthesizeAll(client, batch.map { $0.request() })
        }
        XCTAssertEqual(outputs.count, batch.count)
        return (LiveService.seconds(elapsed), outputs)
    }

    /// 每个阶段的音频总时长、各句生成耗时之和，便于看清是排队空转还是 GPU 争用。
    private static func printPhase(_ name: String, _ outputs: [SynthesisOutput], wall: Double) {
        let audio = outputs.reduce(0) { $0 + $1.metadata.audioSeconds }
        let generation = outputs.reduce(0) { $0 + $1.metadata.generationSeconds }
        print(String(format: "M1-INFO %@ wall=%.2fs audio=%.1fs sumGeneration=%.2fs throughput=%.2f audio-s/s",
                     name, wall, audio, generation, audio / wall))
    }

    func testSameSeedIsReproducible() async throws {
        let client = smallClient()
        let item = try sentence("zh-narr-1")
        let first = try await client.synthesize(item.request(seed: 7))
        let second = try await client.synthesize(item.request(seed: 7))

        let workers = try await client.status().workers.map(\.pid)
        XCTAssertEqual(workers.count, 1)
        for pid in workers { kill(pid, SIGKILL) }
        let workersGone = await LiveService.waitGone(workers, timeout: .seconds(5))
        XCTAssertTrue(workersGone)
        let third = try await client.synthesize(item.request(seed: 7))
        let newWorkers = try await client.status().workers.map(\.pid)
        XCTAssertTrue(Set(newWorkers).isDisjoint(with: workers), "第三次应在新的工作进程上合成")

        let services = LiveService.pids(executable: LiveService.servicePath)
        XCTAssertEqual(services.count, 1)
        for pid in services { kill(pid, SIGKILL) }
        let serviceGone = await LiveService.waitGone(services, timeout: .seconds(5))
        XCTAssertTrue(serviceGone)
        let fourth = try await client.synthesize(item.request(seed: 7))

        let reference = LiveService.samples(first.pcm)
        XCTAssertFalse(reference.isEmpty)
        for (name, output) in [("同进程第二次", second), ("新工作进程", third), ("服务重启后", fourth)] {
            let other = LiveService.samples(output.pcm)
            XCTAssertEqual(other.count, reference.count, name)
            XCTAssertLessThan(LiveService.maxAbsDiff(reference, other), 1e-3, name)
        }
    }

    /// 情绪指令真的送进了模型：同一句、同一种子，不带指令与“非常生气”合成出来的音频不同，且都非空。
    func testEmotionInstructChangesAudio() async throws {
        let client = smallClient()
        let item = try sentence("zh-narr-1")
        let neutral = try await client.synthesize(item.request(seed: 11))
        let angry = try await client.synthesize(SynthesisRequest(
            id: UUID().uuidString, text: item.text, voice: item.voiceName,
            language: item.lang.lowercased(), seed: 11, instruct: "用非常生气、怒气冲冲的语气说"
        ))
        let plain = LiveService.samples(neutral.pcm)
        let styled = LiveService.samples(angry.pcm)
        XCTAssertFalse(plain.isEmpty)
        XCTAssertFalse(styled.isEmpty)
        let differs = plain.count != styled.count || LiveService.maxAbsDiff(plain, styled) > 1e-3
        XCTAssertTrue(differs, "带情绪指令的音频应与不带时不同")
        print("M2-INFO emotion neutral=\(neutral.metadata.audioSeconds)s angry=\(angry.metadata.audioSeconds)s")
    }

    func testWorkerKilledMidRequestIsRetried() async throws {
        let client = smallClient()
        _ = try await warmUp(client)
        let request = try sentence("zh-long").request()
        let task = Task { try await client.synthesize(request) }
        try await Task.sleep(for: .seconds(1))
        let busy = try await client.status().workers.filter { $0.state == .busy }.map(\.pid)
        XCTAssertEqual(busy.count, 1)
        for pid in busy { kill(pid, SIGKILL) }

        let output = try await task.value
        XCTAssertFalse(output.pcm.isEmpty)
        let after = try await client.status().workers.map(\.pid)
        XCTAssertFalse(after.isEmpty)
        XCTAssertTrue(Set(after).isDisjoint(with: busy), "status 里应是新的 PID")
    }

    func testServiceKilledMidRequestIsRetriedAndWorkersExit() async throws {
        let client = smallClient()
        let warm = try await warmUp(client)
        let oldWorkers = warm.workers.map(\.pid)
        XCTAssertEqual(oldWorkers.count, 1)
        let request = try sentence("zh-long").request()
        let task = Task { try await client.synthesize(request) }
        try await Task.sleep(for: .seconds(1))
        let services = LiveService.pids(executable: LiveService.servicePath)
        XCTAssertEqual(services.count, 1)
        for pid in services { kill(pid, SIGKILL) }

        let workersGone = await LiveService.waitGone(oldWorkers, timeout: .seconds(2))
        XCTAssertTrue(workersGone, "旧工作进程应在 2 秒内随服务退出")
        let output = try await task.value
        XCTAssertFalse(output.pcm.isEmpty)
        XCTAssertEqual(client.retryCount, 1)
    }

    func testCancelReturnsQuickly() async throws {
        let client = smallClient()
        _ = try await warmUp(client)
        let request = try sentence("zh-long").request()
        let task = Task { try await client.synthesize(request) }
        try await Task.sleep(for: .seconds(1))
        let clock = ContinuousClock()
        let start = clock.now
        task.cancel()
        let result = await task.result
        let elapsed = clock.now - start
        print(String(format: "M1-INFO cancel returned in %.1fms", LiveService.seconds(elapsed) * 1000))
        XCTAssertLessThan(elapsed, .milliseconds(500))
        switch result {
        case .success: XCTFail("应抛出 cancelled")
        case .failure(let error): XCTAssertEqual((error as? InferenceError)?.kind, .cancelled)
        }
    }

    func testCancelThenImmediateSynthesizeSucceeds() async throws {
        let client = smallClient()
        let warm = try await warmUp(client)
        let worker = try XCTUnwrap(warm.workers.first?.pid)
        let next = try sentence("zh-narr-2")
        let reference = try await client.synthesize(next.request(seed: 11))

        let long = try sentence("zh-long").request()
        let task = Task { try await client.synthesize(long) }
        try await Task.sleep(for: .seconds(1))
        task.cancel()
        if case .success = await task.result { XCTFail("长句应被取消") }

        // 取消一返回就合成下一句：上一句的生产者可能还在跑当前一步
        let output = try await client.synthesize(next.request(seed: 11))
        XCTAssertFalse(output.pcm.isEmpty)
        let after = try await client.status().workers.map(\.pid)
        XCTAssertEqual(after, [worker], "工作进程不应崩溃或被替换")
        let a = LiveService.samples(reference.pcm)
        let b = LiveService.samples(output.pcm)
        XCTAssertEqual(a.count, b.count, "取消后的合成应与之前同 seed 的结果一致")
        XCTAssertLessThan(LiveService.maxAbsDiff(a, b), 1e-3)
    }

    func testUnsupportedVoiceAndLanguage() async throws {
        let client = smallClient()
        let base = try sentence("zh-narr-1").request()
        var badVoice = base
        badVoice.voice = "nobody"
        do {
            _ = try await client.synthesize(badVoice)
            XCTFail("应报 unsupportedVoice")
        } catch {
            XCTAssertEqual(error.kind, .unsupportedVoice)
        }
        var badLanguage = base
        badLanguage.id = UUID().uuidString
        badLanguage.language = "klingon"
        do {
            _ = try await client.synthesize(badLanguage)
            XCTFail("应报 unsupportedLanguage")
        } catch {
            XCTAssertEqual(error.kind, .unsupportedLanguage)
        }
    }

    func testTenSecondsOfAudioCrossesXpcQuickly() async throws {
        let client = smallClient()
        _ = try await warmUp(client)
        // 约 10 秒：两句中文叙述拼成一句
        let text = try ["zh-narr-1", "zh-narr-3"].map { try sentence($0).text }.joined()
        let request = SynthesisRequest(id: UUID().uuidString, text: text, voice: "vivian", language: "chinese", seed: 42)
        let clock = ContinuousClock()
        var output: SynthesisOutput?
        let total = try await clock.measure { output = try await client.synthesize(request) }
        let meta = try XCTUnwrap(output).metadata
        let overhead = LiveService.seconds(total) - meta.generationSeconds
        print(String(format: "M1-INFO audio=%.2fs generation=%.3fs overhead=%.1fms",
                     meta.audioSeconds, meta.generationSeconds, overhead * 1000))
        XCTAssertGreaterThan(meta.audioSeconds, 7)
        XCTAssertLessThan(overhead, 0.1)
    }
}
