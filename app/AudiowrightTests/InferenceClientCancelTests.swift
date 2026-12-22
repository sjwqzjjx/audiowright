// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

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
