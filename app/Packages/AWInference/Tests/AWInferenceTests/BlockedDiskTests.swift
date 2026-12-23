// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import Testing
import AWInferenceProtocol
@testable import AWInference

/// 外置盘卡住：目录扫描不能占住调度者，也不能让请求无限等待。
struct BlockedDiskTests {
    /// 打开前一直卡住的扫描。
    private final class Gate: @unchecked Sendable {
        private let lock = NSCondition()
        private var blocked = false
        private var count = 0
        var scans: Int { lock.withLock { count } }

        func block(_ value: Bool) { lock.withLock { blocked = value; lock.broadcast() } }

        func scan(_ root: URL) -> ModelTable {
            lock.lock()
            count += 1
            while blocked { lock.wait() }
            lock.unlock()
            return ModelCatalog(root: root).table()
        }
    }

    private func fixture(_ timeout: Duration) throws -> (Scheduler, FakeLauncher, Gate, ServiceConfig) {
        let root = try TestModels.makeRoot()
        try TestModels.install(.qwen3CustomVoice0_6B, in: root)
        let gate = Gate(), launcher = FakeLauncher()
        let scheduler = Scheduler(launcher: launcher, scan: { gate.scan($0) }, scanTimeout: timeout)
        return (scheduler, launcher, gate, ServiceConfig(modelsRoot: root.path, memoryLimitMB: 4096))
    }

    private func request(_ id: String, model: ModelID? = nil) -> SynthesisRequest {
        SynthesisRequest(id: id, text: "你好", voice: "vivian", language: "chinese", seed: 7, model: model)
    }

    @Test func stuckScanDoesNotBlockStatusCancelOrLoadedModel() async throws {
        let (scheduler, launcher, gate, config) = try fixture(.seconds(30))
        defer { gate.block(false); try? FileManager.default.removeItem(atPath: config.modelsRoot) }
        #expect(await scheduler.configure(config).modelID == .qwen3CustomVoice0_6B)
        gate.block(true)
        // 要一个没装的模型：触发重扫并卡住
        let stuck = Task { await scheduler.submit(request("missing", model: .qwen3CustomVoice1_7B)) }
        try #require(await eventually { gate.scans == 2 })
        let start = ContinuousClock.now
        let normal = Task { await scheduler.submit(request("ok")) }
        let worker = try #require(await launcher.waitForLaunches(1).first)
        worker.emitReady()
        try #require(await worker.waitForSynthesize(count: 1))
        #expect(await scheduler.status().workers.count == 1)
        await scheduler.tick()
        await scheduler.cancel(id: "missing")
        worker.emitResult(for: "ok")
        #expect(await normal.value.success != nil)
        #expect(ContinuousClock.now - start < .seconds(2))
        gate.block(false)
        #expect(await stuck.value.failure?.kind == .cancelled)
    }

    @Test func stuckConfigureTimesOutAsUnavailableAndRecovers() async throws {
        let (scheduler, launcher, gate, config) = try fixture(.milliseconds(80))
        defer { gate.block(false); try? FileManager.default.removeItem(atPath: config.modelsRoot) }
        gate.block(true)
        let status = await scheduler.configure(config)
        #expect(status.configured && status.modelID == nil)
        #expect(status.degradedReason?.contains("没有响应") == true)
        #expect(await scheduler.submit(request("a")).failure?.kind == .serviceUnavailable)
        // 卡住期间不会越开越多线程
        #expect(gate.scans == 1)
        gate.block(false)
        let task = Task { await scheduler.submit(request("b")) }
        let worker = try #require(await launcher.waitForLaunches(1).first)
        worker.emitReady()
        try #require(await worker.waitForSynthesize(count: 1))
        worker.emitResult(for: "b")
        #expect(await task.value.success != nil)
    }

    /// 同一目录之前读过：盘暂时没响应时，已加载的模型继续做。
    @Test func reconfigureKeepsKnownModelsWhileDiskIsStuck() async throws {
        let (scheduler, _, gate, config) = try fixture(.milliseconds(500))
        defer { gate.block(false); try? FileManager.default.removeItem(atPath: config.modelsRoot) }
        #expect(await scheduler.configure(config).modelID == .qwen3CustomVoice0_6B)
        gate.block(true)
        #expect(await scheduler.configure(config).modelID == .qwen3CustomVoice0_6B)
    }

    /// 盘掉线时目录查不到，不能因此误以为换了目录而丢掉已知的模型。
    @Test func reconfigureKeepsKnownModelsWhenDirectoryVanishes() async throws {
        let (scheduler, _, gate, config) = try fixture(.milliseconds(80))
        defer { gate.block(false) }
        #expect(await scheduler.configure(config).modelID == .qwen3CustomVoice0_6B)
        gate.block(true)
        try FileManager.default.removeItem(atPath: config.modelsRoot)
        #expect(await scheduler.configure(config).modelID == .qwen3CustomVoice0_6B)
    }

    /// 不带 isDirectory 的文件 URL 会去查磁盘。调度者的源码里不允许出现这类写法。
    @Test func schedulerSourcesNeverProbeDisk() throws {
        let package = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .deletingLastPathComponent()
        let sources = package.appendingPathComponent("Sources/AWInference")
        let names = try FileManager.default.contentsOfDirectory(atPath: sources.path)
            .filter { $0.hasPrefix("Scheduler") || $0 == "BlockingIO.swift" }
        #expect(names.count > 6)
        for name in names {
            let lines = try String(contentsOf: sources.appendingPathComponent(name), encoding: .utf8).split(separator: "\n")
            for line in lines where !line.contains("isDirectory:") {
                for call in ["URL(fileURLWithPath", "appendingPathComponent(", "FileManager", "resolvingSymlinks"] {
                    #expect(!line.contains(call), "\(name) 会碰磁盘：\(line)")
                }
            }
        }
    }

    @Test func blockingReadReturnsImmediatelyOnCancel() async throws {
        let release = DispatchSemaphore(value: 0)
        defer { release.signal() }
        let task = Task { try await BlockingIO.run(timeout: .seconds(30)) { release.wait() } }
        try await Task.sleep(for: .milliseconds(30))
        let start = ContinuousClock.now
        task.cancel()
        #expect(await task.result.failure is CancellationError)
        #expect(ContinuousClock.now - start < .seconds(1))
    }
}
