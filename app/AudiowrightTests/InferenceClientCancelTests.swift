// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import AWInferenceProtocol
import XCTest
@testable import Audiowright

/// 进程内假服务（匿名 NSXPCListener），记录收到的调用；不依赖真实 XPC 服务和模型。
private final class FakeService: NSObject, InferenceServiceXPC, NSXPCListenerDelegate, @unchecked Sendable {
    private let lock = NSLock()
    private var log: [String] = []
    private var held: [(Data?, Data?, Data?) -> Void] = []
    var configureDelay: TimeInterval = 0
    var idleWorkers = 0
    var holdError: InferenceError?
    let listener = NSXPCListener.anonymous()

    override init() {
        super.init()
        listener.delegate = self
        listener.resume()
    }

    var calls: [String] { lock.withLock { log } }

    func makeConnection() -> NSXPCConnection {
        let conn = NSXPCConnection(listenerEndpoint: listener.endpoint)
        conn.remoteObjectInterface = NSXPCInterface(with: InferenceServiceXPC.self)
        return conn
    }

    func listener(_ listener: NSXPCListener, shouldAcceptNewConnection c: NSXPCConnection) -> Bool {
        c.exportedInterface = NSXPCInterface(with: InferenceServiceXPC.self)
        c.exportedObject = self
        c.resume()
        return true
    }

    func synthesize(_ request: Data, reply: @escaping (Data?, Data?, Data?) -> Void) {
        lock.withLock {
            log.append("synthesize")
            held.append(reply)  // 不回复：模拟合成进行中
        }
    }

    /// 回复扣住的合成请求。
    func finish(_ output: SynthesisOutput) throws {
        let metadata = try JSONEncoder().encode(output.metadata)
        let replies = lock.withLock {
            defer { held.removeAll() }
            return held
        }
        for reply in replies { reply(output.pcm, metadata, nil) }
    }

    func generate(_ request: Data, reply: @escaping (Data?, Data?, Data?) -> Void) {
        lock.withLock {
            log.append("generate")
            held.append(reply)
        }
    }

    func cancel(requestID: String) { lock.withLock { log.append("cancel:\(requestID)") } }

    func configure(_ config: Data, reply: @escaping (Data) -> Void) {
        lock.withLock { log.append("configure") }
        let status = (try? JSONEncoder().encode(ServiceStatus(configured: true))) ?? Data()
        nonisolated(unsafe) let reply = reply
        DispatchQueue.global().asyncAfter(deadline: .now() + configureDelay) { reply(status) }
    }

    func unloadIdleWorkers(reply: @escaping (Int) -> Void) {
        let count = lock.withLock {
            log.append("unload")
            defer { idleWorkers = 0 }
            return idleWorkers
        }
        reply(count)
    }

    func holdMemory(requestID: String, peakMB: Int, reply: @escaping (Data?) -> Void) {
        lock.withLock { log.append("hold:\(requestID):\(peakMB)") }
        reply(holdError.flatMap { try? JSONEncoder().encode($0) })
    }

    func releaseMemory(requestID: String) { lock.withLock { log.append("release:\(requestID)") } }

    func status(reply: @escaping (Data) -> Void) {
        reply((try? JSONEncoder().encode(ServiceStatus(configured: true))) ?? Data())
    }
}

final class InferenceClientCancelTests: XCTestCase {
    private let request = SynthesisRequest(id: "req-1", text: "你好", voice: "vivian", language: "zh", seed: 1)

    private func makeClient(_ service: FakeService) -> InferenceClient {
        InferenceClient(config: { ServiceConfig(modelsRoot: "/tmp/x", memoryLimitMB: 4096) },
                        makeConnection: { service.makeConnection() })
    }

    private func waitUntil(_ what: String, _ condition: () -> Bool) async throws {
        for _ in 0..<200 where !condition() { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertTrue(condition(), what)
    }

    func testUnresponsiveModelDirectoryTimesOutAndLateReplyDoesNotGenerate() async throws {
        let service = FakeService()
        service.configureDelay = 0.3
        let client = InferenceClient(controlTimeout: 0.08,
            config: { ServiceConfig(modelsRoot: "/tmp/x", memoryLimitMB: 4096) },
            makeConnection: { service.makeConnection() })
        let request = GenerationRequest(mode: .music, prompt: "钢琴", seconds: 20, seed: 42)
        do {
            _ = try await client.generate(request)
            XCTFail("模型目录阻塞时应超时")
        } catch {
            XCTAssertEqual(error.kind, .serviceUnavailable)
        }
        try await Task.sleep(for: .milliseconds(400))
        XCTAssertEqual(service.calls, ["configure"])
        XCTAssertEqual(client.retryCount, 0)
    }

    func testUnresponsiveGeneratorSendsCancelAndDoesNotRetry() async throws {
        let service = FakeService()
        let client = InferenceClient(generationTimeout: 0.1,
            config: { ServiceConfig(modelsRoot: "/tmp/x", memoryLimitMB: 4096) },
            makeConnection: { service.makeConnection() })
        let request = GenerationRequest(mode: .music, prompt: "钢琴", seconds: 20, seed: 42)
        do {
            _ = try await client.generate(request)
            XCTFail("生成服务未回复时应超时")
        } catch {
            XCTAssertEqual(error.kind, .timedOut)
        }
        try await waitUntil("服务收到停止请求") { service.calls.contains("cancel:\(request.id.uuidString)") }
        XCTAssertEqual(service.calls.filter { $0 == "generate" }.count, 1)
        XCTAssertEqual(client.retryCount, 0)
    }

    func testCancelGenerationSendsIDWithoutRetry() async throws {
        let service = FakeService()
        let client = makeClient(service)
        let request = GenerationRequest(mode: .music, prompt: "钢琴", seconds: 20, seed: 42)
        let task = Task { try await client.generate(request) }
        try await waitUntil("生成请求已到服务") { service.calls.contains("generate") }
        task.cancel()
        try await waitUntil("生成已取消") { service.calls.contains("cancel:\(request.id.uuidString)") }
        client.currentConnection().invalidate()
        _ = await task.result
        XCTAssertEqual(service.calls.filter { $0 == "generate" }.count, 1)
        XCTAssertEqual(client.retryCount, 0)
    }

    func testGenerationDoesNotRetryAfterConnectionLoss() async throws {
        let service = FakeService()
        let client = makeClient(service)
        let request = GenerationRequest(mode: .soundEffect, prompt: "细雨", seconds: 5, seed: 0)
        let task = Task { try await client.generate(request) }
        try await waitUntil("生成请求已到服务") { service.calls.contains("generate") }
        client.currentConnection().invalidate()
        do {
            _ = try await task.value
            XCTFail("断开连接后不能返回候选")
        } catch {
            XCTAssertEqual((error as? InferenceError)?.kind, .serviceUnavailable)
        }
        XCTAssertEqual(service.calls.filter { $0 == "generate" }.count, 1)
        XCTAssertEqual(client.retryCount, 0)
    }

    func testCancelledBeforeStartNeverSendsSynthesize() async throws {
        let service = FakeService()
        let client = makeClient(service)
        let req = request
        let task = Task {
            // 先让自己进入已取消状态，再发起请求
            withUnsafeCurrentTask { $0?.cancel() }
            return try await client.synthesize(req)
        }
        do {
            _ = try await task.value
            XCTFail("应抛出 cancelled")
        } catch {
            XCTAssertEqual((error as? InferenceError)?.kind, .cancelled)
        }
        XCTAssertFalse(service.calls.contains("synthesize"))
    }

    func testCancelDuringConfigureNeverSendsSynthesize() async throws {
        let service = FakeService()
        service.configureDelay = 0.5
        let client = makeClient(service)
        let req = request
        let task = Task { try await client.synthesize(req) }
        try await waitUntil("configure 已到服务") { service.calls.contains("configure") }
        task.cancel()
        do {
            _ = try await task.value
            XCTFail("应抛出 cancelled")
        } catch {
            XCTAssertEqual((error as? InferenceError)?.kind, .cancelled)
        }
        XCTAssertFalse(service.calls.contains("synthesize"))
    }

    func testCancelAfterSendDeliversCancelToService() async throws {
        let service = FakeService()
        let client = makeClient(service)
        let req = request
        let task = Task { try await client.synthesize(req) }
        try await waitUntil("synthesize 已到服务") { service.calls.contains("synthesize") }
        task.cancel()
        try await waitUntil("cancel 已到服务") { service.calls.contains("cancel:req-1") }
    }

    /// 服务或外置盘卡住时一直不回复：取消也要立即回到界面。
    func testCancelReturnsImmediatelyWithoutServiceReply() async throws {
        let service = FakeService()
        let client = makeClient(service)
        let req = request
        let generation = GenerationRequest(mode: .music, prompt: "钢琴", seconds: 20, seed: 42)
        let tasks = [Task { _ = try await client.synthesize(req) }, Task { _ = try await client.generate(generation) }]
        try await waitUntil("请求已到服务") { service.calls.contains("synthesize") && service.calls.contains("generate") }
        let done = expectation(description: "取消后立即返回")
        Task {
            for task in tasks {
                task.cancel()
                do { try await task.value; XCTFail("应抛出 cancelled") }
                catch { XCTAssertEqual((error as? InferenceError)?.kind, .cancelled) }
            }
            done.fulfill()
        }
        await fulfillment(of: [done], timeout: 2)
        try await waitUntil("服务也收到取消") { service.calls.contains("cancel:req-1") }
    }

    /// 克隆合成期间撤销授权：结果已经做出来也不能交给渲染器。没撤销时照常返回。
    func testVoiceRevokedDuringSynthesisDiscardsTheResult() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let vault = VoiceVault(root: root.appendingPathComponent("声音库"))
        let sample = Data(repeating: 0x3e, count: 2_400 * 4)
        let voice = try vault.save(name: "旁白", language: "zh", source: "录音.wav", original: Data([1]), pcm: sample,
                                   transcript: "你好", consent: .authorized(owner: "李", license: "仅限本书", proof: Data([2])))
        let service = FakeService()
        let engine = XpcTtsEngine(client: makeClient(service), vault: vault)
        let output = SynthesisOutput(pcm: sample, metadata: SynthesisMetadata(
            sampleRate: 24_000, modelID: .base17B, audioSeconds: 0.1, generationSeconds: 0.1, workerPeakMemoryMB: 1))
        for revoking in [false, true] {
            let sent = service.calls.filter { $0 == "synthesize" }.count
            let task = Task {
                try await engine.synthesize(req: TtsRequest(text: "你好", voiceId: voice.id, language: "zh", seed: 1))
            }
            try await waitUntil("合成请求已到服务") { service.calls.filter { $0 == "synthesize" }.count == sent + 1 }
            if revoking { try vault.revoke(voice.id) }
            try service.finish(output)
            switch await task.result {
            case let .success(audio):
                XCTAssertFalse(revoking, "撤销后不应交出音频")
                XCTAssertEqual(audio.pcmF32le, sample)
            case let .failure(error):
                XCTAssertTrue(revoking, "\(error)")
                XCTAssertEqual(error.localizedDescription, VoiceVaultError.revoked.localizedDescription)
            }
        }
    }

    /// 配置超时按“推理服务不可用”上报，渲染器据此停下等待，不把句子标成失败。
    func testConfigureTimeoutPausesRendererInsteadOfFailingSegment() async throws {
        let service = FakeService()
        service.configureDelay = 0.5
        let client = InferenceClient(controlTimeout: 0.08,
            config: { ServiceConfig(modelsRoot: "/tmp/x", memoryLimitMB: 4096) },
            makeConnection: { service.makeConnection() })
        let engine = XpcTtsEngine(client: client)
        do {
            _ = try await engine.synthesize(req: TtsRequest(text: "你好", voiceId: "qwen3:vivian", language: "zh", seed: 1))
            XCTFail("应超时")
        } catch EngineError.Unavailable {
        } catch { XCTFail("应为 Unavailable，实际 \(error)") }
        XCTAssertFalse(service.calls.contains("synthesize"))
    }

    func testUnresponsiveSynthesisStopsServiceAndReportsUnavailable() async throws {
        let service = FakeService()
        let client = InferenceClient(synthesisTimeout: 0.1,
            config: { ServiceConfig(modelsRoot: "/tmp/x", memoryLimitMB: 4096) },
            makeConnection: { service.makeConnection() })
        do {
            _ = try await client.synthesize(request)
            XCTFail("应超时")
        } catch { XCTAssertEqual(error.kind, .serviceUnavailable) }
        try await waitUntil("服务收到停止请求") { service.calls.contains("cancel:req-1") }
        XCTAssertEqual(client.retryCount, 0)
    }

    func testRefusedMemoryHoldIsReportedAndReleased() async throws {
        let service = FakeService()
        let client = makeClient(service)
        try await client.holdMemory(id: "a", peakMB: 2048)
        client.releaseMemory(id: "a")
        try await waitUntil("已归还") { service.calls.contains("release:a") }
        service.holdError = InferenceError(.serviceUnavailable, "还有声音在合成")
        do {
            try await client.holdMemory(id: "b", peakMB: 2048)
            XCTFail("应被拒绝")
        } catch { XCTAssertEqual(error.message, "还有声音在合成") }
        try await waitUntil("失败也归还") { service.calls.contains("release:b") }
    }

    func testUnloadIdleWorkersReturnsCount() async throws {
        let service = FakeService()
        service.idleWorkers = 2
        let client = makeClient(service)
        let first = try await client.unloadIdleWorkers()
        XCTAssertEqual(first, 2)
        let second = try await client.unloadIdleWorkers()
        XCTAssertEqual(second, 0)
        XCTAssertEqual(service.calls.filter { $0 == "unload" }.count, 2)
    }

    func testResetOnlyInvalidatesFailedConnection() {
        let service = FakeService()
        let client = makeClient(service)
        let conn1 = client.currentConnection()
        client.resetConnection(conn1)
        let conn2 = client.currentConnection()
        XCTAssertFalse(conn1 === conn2)
        // 另一个请求晚到的 reset(conn1) 不能作废别人已换上的 conn2
        client.resetConnection(conn1)
        XCTAssertTrue(client.currentConnection() === conn2)
    }
}
