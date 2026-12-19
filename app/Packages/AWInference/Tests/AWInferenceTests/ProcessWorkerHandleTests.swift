// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import Testing
import AWInferenceProtocol
import AWWorkerProtocol
@testable import AWInference

/// 在后台任务里收集事件。任务只持有事件流，不持有句柄，句柄才能被释放。
final class EventReader: @unchecked Sendable {
    private let lock = NSLock()
    private var items: [WorkerEvent] = []
    private var finished = false

    init(_ events: AsyncStream<WorkerEvent>) {
        Task { [self] in
            for await event in events {
                append(event)
            }
            markFinished()
        }
    }

    private func append(_ event: WorkerEvent) { lock.lock(); items.append(event); lock.unlock() }
    private func markFinished() { lock.lock(); finished = true; lock.unlock() }

    var events: [WorkerEvent] { lock.lock(); defer { lock.unlock() }; return items }
    var streamFinished: Bool { lock.lock(); defer { lock.unlock() }; return finished }

    func wait(timeout: Duration = .seconds(10), where match: @Sendable (WorkerEvent) -> Bool) async -> WorkerEvent? {
        let deadline = ContinuousClock.now + timeout
        while ContinuousClock.now < deadline {
            if let hit = events.first(where: match) { return hit }
            try? await Task.sleep(for: .milliseconds(5))
        }
        return nil
    }

    func waitForStreamEnd(timeout: Duration = .seconds(10)) async -> Bool {
        let deadline = ContinuousClock.now + timeout
        while ContinuousClock.now < deadline {
            if streamFinished { return true }
            try? await Task.sleep(for: .milliseconds(5))
        }
        return false
    }
}

struct ProcessWorkerHandleTests {
    static let workerName = "aw-fake-tts-worker"

    /// 找假工作进程：AW_FAKE_WORKER → .xctest 包所在目录 → 由 #filePath 推出的 .build/debug。
    static func workerURL(filePath: String = #filePath) -> URL? {
        let fm = FileManager.default
        if let path = ProcessInfo.processInfo.environment["AW_FAKE_WORKER"], fm.isExecutableFile(atPath: path) {
            return URL(fileURLWithPath: path)
        }
        for bundle in Bundle.allBundles where bundle.bundleURL.pathExtension == "xctest" {
            let url = bundle.bundleURL.deletingLastPathComponent().appendingPathComponent(workerName)
            if fm.isExecutableFile(atPath: url.path) { return url }
        }
        // 包目录 = Tests/AWInferenceTests/xxx.swift 往上三级
        let packageDir = URL(fileURLWithPath: filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        let url = packageDir.appendingPathComponent(".build/debug").appendingPathComponent(workerName)
        return fm.isExecutableFile(atPath: url.path) ? url : nil
    }

    static func makeModelDir() throws -> URL {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("aw-ph-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        try Data(WorkerLoopTests.configJSON.utf8).write(to: dir.appendingPathComponent("config.json"))
        return dir
    }

    static func launch(environment: [String: String]? = nil) throws -> any WorkerHandle {
        guard let url = workerURL() else {
            Issue.record("找不到 aw-fake-tts-worker，请先运行 swift build")
            throw CocoaError(.fileNoSuchFile)
        }
        let env = ProcessInfo.processInfo.environment.merging(environment ?? [:]) { $1 }
        return try ProcessWorkerLauncher(executable: url, environment: env).launch()
    }

    static func job(_ id: String, _ text: String) -> SchedulerToWorker {
        .synthesize(WorkerJob(id: id, text: text, voice: "vivian", language: "chinese", seed: 1))
    }

    static func isReady(_ e: WorkerEvent) -> Bool {
        if case .message(.ready, _) = e { return true }
        return false
    }

    static func isExit(_ e: WorkerEvent) -> Bool {
        if case .exited = e { return true }
        return false
    }

    @Test func realProcessLoadsAndSynthesizes() async throws {
        let dir = try Self.makeModelDir()
        defer { try? FileManager.default.removeItem(at: dir) }
        let handle = try Self.launch()
        let reader = EventReader(handle.events)
        handle.send(.load(modelDir: dir.path, modelID: .qwen3CustomVoice0_6B))
        let ready = await reader.wait(where: Self.isReady)
        guard case .message(.ready(let voices, _, let rate), _)? = ready else {
            Issue.record("没有收到 ready：\(reader.events)"); handle.terminate(); return
        }
        #expect(voices == ["ryan", "vivian"])
        #expect(rate == 24000)

        handle.send(Self.job("j1", "你好世界"))
        let result = await reader.wait { if case .message(.result, _) = $0 { return true } else { return false } }
        guard case .message(.result(let id, let meta), let payload)? = result else {
            Issue.record("没有收到 result：\(reader.events)"); handle.terminate(); return
        }
        #expect(id == "j1")
        #expect(payload.count == 4 * 240 * 4)
        #expect(meta.sampleRate == 24000)

        handle.send(.shutdown)
        let exit = await reader.wait(where: Self.isExit)
        #expect(exit == .exited(status: 0))
        #expect(await reader.waitForStreamEnd())
        // exited 必须是最后一个事件
        #expect(reader.events.last == .exited(status: 0))
    }

    @Test func realProcessCompletesLlm() async throws {
        let handle = try Self.launch()
        let reader = EventReader(handle.events)
        handle.send(.loadLlm(modelDir: "/tmp/aw-fake-llm", modelID: .qwen3_1_7B))
        guard case .message(.ready, _)? = await reader.wait(where: Self.isReady) else {
            Issue.record("没有收到 ready：\(reader.events)"); handle.terminate(); return
        }
        handle.send(.complete(LlmJob(id: "l1", system: "s", user: "你好", schemaJSON: #"{"type":"object"}"#,
                                     maxTokens: 10, temperature: 0.3, seed: 1)))
        let done = await reader.wait { if case .message(.completed, _) = $0 { return true } else { return false } }
        guard case .message(.completed(let id, let meta), let payload)? = done else {
            Issue.record("没有收到 completed：\(reader.events)"); handle.terminate(); return
        }
        #expect(id == "l1")
        #expect(meta.modelID == .qwen3_1_7B)
        #expect(String(decoding: payload, as: UTF8.self) == #"{"echo":6}"#)
        handle.send(.shutdown)
        #expect(await reader.wait(where: Self.isExit) == .exited(status: 0))
    }

    @Test func crashIsReportedAsExit() async throws {
        let dir = try Self.makeModelDir()
        defer { try? FileManager.default.removeItem(at: dir) }
        let handle = try Self.launch(environment: ["AW_FAKE_CRASH_ON": "BOOM"])
        let reader = EventReader(handle.events)
        handle.send(.load(modelDir: dir.path, modelID: .qwen3CustomVoice0_6B))
        #expect(await reader.wait(where: Self.isReady) != nil)
        handle.send(Self.job("j1", "BOOM"))
        let exit = await reader.wait(where: Self.isExit)
        guard case .exited(let status)? = exit else { Issue.record("没有收到 exited"); return }
        #expect(status != 0)
        #expect(!reader.events.contains { if case .message(.result, _) = $0 { return true } else { return false } })
        // 进程已退出后 send 静默忽略
        handle.send(.shutdown)
        #expect(await reader.waitForStreamEnd())
    }

    @Test func terminateKills() async throws {
        let dir = try Self.makeModelDir()
        defer { try? FileManager.default.removeItem(at: dir) }
        let handle = try Self.launch()
        let reader = EventReader(handle.events)
        handle.send(.load(modelDir: dir.path, modelID: .qwen3CustomVoice0_6B))
        #expect(await reader.wait(where: Self.isReady) != nil)
        handle.terminate()
        let exit = await reader.wait(timeout: .seconds(1), where: Self.isExit)
        #expect(exit != nil)
        #expect(await reader.waitForStreamEnd(timeout: .seconds(1)))
    }

    /// 在独立作用域里启动并释放句柄，返回子进程 pid。
    private func launchAndRelease() async throws -> Int32 {
        let dir = try Self.makeModelDir()
        defer { try? FileManager.default.removeItem(at: dir) }
        let handle = try Self.launch()
        let reader = EventReader(handle.events)
        handle.send(.load(modelDir: dir.path, modelID: .qwen3CustomVoice0_6B))
        #expect(await reader.wait(where: Self.isReady) != nil)
        return handle.pid
    }

    @Test func exitsWhenParentClosesStdin() async throws {
        let pid = try await launchAndRelease()
        let deadline = ContinuousClock.now + .seconds(1)
        var gone = false
        while ContinuousClock.now < deadline {
            if kill(pid, 0) == -1 { gone = true; break }
            try await Task.sleep(for: .milliseconds(10))
        }
        if !gone { kill(pid, SIGKILL) }
        #expect(gone)
    }

    /// 进程已退出但 stdout 迟迟不 EOF（孙进程继承了 stdout）：宽限期过后仍要发 exited。
    @Test func exitedIsForcedWhenStdoutStaysOpen() async throws {
        let launcher = ProcessWorkerLauncher(executable: URL(fileURLWithPath: "/bin/sh"),
                                             arguments: ["-c", "sleep 3 & exit 7"],
                                             exitGrace: .milliseconds(200))
        let handle = try launcher.launch()
        let reader = EventReader(handle.events)
        let started = ContinuousClock.now
        let exit = await reader.wait(timeout: .seconds(2), where: Self.isExit)
        #expect(exit == .exited(status: 7))
        #expect(ContinuousClock.now - started >= .milliseconds(200))
        #expect(await reader.waitForStreamEnd(timeout: .seconds(1)))
        #expect(reader.events.filter(Self.isExit).count == 1)
    }

    @Test func sendAfterExitDoesNotCrash() async throws {
        let handle = try Self.launch()
        let reader = EventReader(handle.events)
        handle.terminate()
        #expect(await reader.wait(timeout: .seconds(2), where: Self.isExit) != nil)
        for _ in 0..<50 { handle.send(.shutdown) }
    }
}
