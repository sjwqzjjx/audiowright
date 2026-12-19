// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWInferenceProtocol
import XCTest
@testable import Audiowright

/// 进程内假服务：completeJSON 按 user 决定行为——"HOLD" 不回复（模拟生成中），"ERR" 回 generationFailed，
/// "BADERR" 回无法解析的错误数据，
/// 其余回显请求里的 schemaJSON。
private final class FakeLlmService: NSObject, InferenceServiceXPC, NSXPCListenerDelegate, @unchecked Sendable {
    private let lock = NSLock()
    private var log: [String] = []
    private var held: [(Data?, Data?, Data?) -> Void] = []
    private var seen: [LlmRequest] = []
    let listener = NSXPCListener.anonymous()

    override init() {
        super.init()
        listener.delegate = self
        listener.resume()
    }

    var calls: [String] { lock.withLock { log } }
    var requests: [LlmRequest] { lock.withLock { seen } }

    func makeConnection() -> NSXPCConnection {
        NSXPCConnection(listenerEndpoint: listener.endpoint)
    }

    func listener(_ listener: NSXPCListener, shouldAcceptNewConnection c: NSXPCConnection) -> Bool {
        c.exportedInterface = NSXPCInterface(with: InferenceServiceXPC.self)
        c.exportedObject = self
        c.resume()
        return true
    }

    func completeJSON(_ request: Data, reply: @escaping (Data?, Data?, Data?) -> Void) {
        guard let decoded = try? JSONDecoder().decode(LlmRequest.self, from: request) else {
            reply(nil, nil, try? JSONEncoder().encode(InferenceError(.invalidRequest, "坏请求")))
            return
        }
        lock.withLock {
            log.append("completeJSON")
            seen.append(decoded)
        }
        if decoded.user == "HOLD" {
            lock.withLock { held.append(reply) }
            return
        }
        if decoded.user == "BADERR" {
            reply(nil, nil, Data("不是 JSON".utf8))
            return
        }
        if decoded.user == "ERR" {
            reply(nil, nil, try? JSONEncoder().encode(InferenceError(.generationFailed, "输出达到 maxTokens（64）仍未结束")))
            return
        }
        let meta = LlmMetadata(modelID: .qwen3_1_7B, promptTokens: 3, outputTokens: 2, generationSeconds: 0.1,
                               workerPeakMemoryMB: 1800)
        reply(Data(decoded.schemaJSON.utf8), try? JSONEncoder().encode(meta), nil)
    }

    func synthesize(_ request: Data, reply: @escaping (Data?, Data?, Data?) -> Void) {
        reply(nil, nil, try? JSONEncoder().encode(InferenceError(.invalidRequest, "不支持")))
    }

    func cancel(requestID: String) { lock.withLock { log.append("cancel:\(requestID)") } }

    func configure(_ config: Data, reply: @escaping (Data) -> Void) {
        lock.withLock { log.append("configure") }
        reply((try? JSONEncoder().encode(ServiceStatus(configured: true))) ?? Data())
    }

    func status(reply: @escaping (Data) -> Void) {
        reply((try? JSONEncoder().encode(ServiceStatus(configured: true))) ?? Data())
    }
}

final class LlmClientTests: XCTestCase {
    /// 字段顺序 b 在 a 前、含中文与转义：必须逐字节原样到达服务。
    private let schema = #"{"type":"object","properties":{"b":{"const":"引号\"与\n换行"},"a":{"type":"integer"}}}"#

    private func makeClient(_ service: FakeLlmService, model: LlmModelID? = nil) -> LlmClient {
        let inference = InferenceClient(config: { ServiceConfig(modelsRoot: "/tmp/x", memoryLimitMB: 4096) },
                                        makeConnection: { service.makeConnection() })
        return LlmClient(client: inference, model: model)
    }

    private func waitUntil(_ what: String, _ condition: () -> Bool) async throws {
        for _ in 0..<200 where !condition() { try await Task.sleep(for: .milliseconds(10)) }
        XCTAssertTrue(condition(), what)
    }

    func testCompleteJSONReturnsText() async throws {
        let service = FakeLlmService()
        let client = makeClient(service, model: .qwen3_4B)
        let text = try await client.completeJSON(system: "系统", user: "你好", schemaJSON: schema,
                                                 maxTokens: 64, temperature: 0.3, seed: 42)
        XCTAssertEqual(Array(text.utf8), Array(schema.utf8))
        let sent = try XCTUnwrap(service.requests.first)
        XCTAssertEqual(Array(sent.schemaJSON.utf8), Array(schema.utf8))
        XCTAssertEqual(sent.system, "系统")
        XCTAssertEqual(sent.maxTokens, 64)
        XCTAssertEqual(sent.temperature, 0.3)
        XCTAssertEqual(sent.seed, 42)
        XCTAssertEqual(sent.model, .qwen3_4B)
        XCTAssertFalse(sent.id.isEmpty)
        XCTAssertEqual(service.calls.first, "configure", "首次调用前应先 configure")
    }

    func testServiceErrorIsThrown() async throws {
        let service = FakeLlmService()
        let client = makeClient(service)
        do {
            _ = try await client.completeJSON(system: "", user: "ERR", schemaJSON: schema, maxTokens: 64,
                                              temperature: 0.3, seed: 1)
            XCTFail("应抛错")
        } catch {
            XCTAssertEqual(error.kind, .generationFailed)
            XCTAssertEqual(error.message, "输出达到 maxTokens（64）仍未结束")
        }
        XCTAssertEqual(service.calls.filter { $0 == "completeJSON" }.count, 1, "服务端错误不重试")
    }

    func testUnparsableErrorFallsBackToGenerationFailed() async throws {
        let service = FakeLlmService()
        let client = makeClient(service)
        do {
            _ = try await client.completeJSON(system: "", user: "BADERR", schemaJSON: schema, maxTokens: 64,
                                              temperature: 0.3, seed: 1)
            XCTFail("应抛错")
        } catch {
            XCTAssertEqual(error.kind, .generationFailed)
        }
    }

    func testCompleteReturnsMetadata() async throws {
        let service = FakeLlmService()
        let client = makeClient(service)
        let output = try await client.complete(system: "", user: "你好", schemaJSON: schema, maxTokens: 64,
                                               temperature: 0.3, seed: 1)
        XCTAssertEqual(Array(output.text.utf8), Array(schema.utf8))
        XCTAssertEqual(output.metadata.modelID, LlmModelID.qwen3_1_7B)
        XCTAssertEqual(output.metadata.outputTokens, 2)
        XCTAssertEqual(output.metadata.workerPeakMemoryMB, 1800)
    }

    func testCancelDeliversCancelToService() async throws {
        let service = FakeLlmService()
        let client = makeClient(service)
        let schema = self.schema
        let task = Task {
            try await client.completeJSON(system: "", user: "HOLD", schemaJSON: schema, maxTokens: 64,
                                          temperature: 0.3, seed: 1)
        }
        try await waitUntil("completeJSON 已到服务") { service.calls.contains("completeJSON") }
        task.cancel()
        let id = try XCTUnwrap(service.requests.first?.id)
        try await waitUntil("cancel 已到服务") { service.calls.contains("cancel:\(id)") }
    }

    func testCancelledBeforeStartNeverSends() async throws {
        let service = FakeLlmService()
        let client = makeClient(service)
        let schema = self.schema
        let task = Task {
            withUnsafeCurrentTask { $0?.cancel() }
            return try await client.completeJSON(system: "", user: "你好", schemaJSON: schema, maxTokens: 64,
                                                 temperature: 0.3, seed: 1)
        }
        do {
            _ = try await task.value
            XCTFail("应抛出 cancelled")
        } catch {
            XCTAssertEqual((error as? InferenceError)?.kind, .cancelled)
        }
        XCTAssertFalse(service.calls.contains("completeJSON"))
    }
}
