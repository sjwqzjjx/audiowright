// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import Testing
import AWInferenceProtocol
import AWWorkerProtocol
@testable import AWInference

struct SchedulerLifecycleTests {
    static let small = ModelID.qwen3CustomVoice0_6B
    static let large = ModelID.qwen3CustomVoice1_7B

    // MARK: - 取消

    @Test func cancelQueuedRequest() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 4096)
        let worker = try #require(try await busyWorkers(h, ["r1"]).first)
        await h.submit("r2")
        #expect(await h.scheduler.status().queued == 1)
        await h.scheduler.cancel(id: "r2")
        #expect(await h.result("r2")?.failure?.kind == .cancelled)
        try await complete(h, worker)
        #expect(worker.synthesizedIDs == ["r1"])
        #expect(!worker.messages.contains(.cancel(id: "r2")))
        await h.finish()
    }

    /// cancel 先于 synthesize 到达（XPC 两个处理任务乱序）：之后提交同一 id 立即 .cancelled，不派发。
    @Test func cancelBeforeSubmitIsHonored() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 4096)
        await h.scheduler.cancel(id: "r1")
        await h.submit("r1")
        #expect(await h.result("r1")?.failure?.kind == .cancelled)
        #expect(h.launcher.launched.isEmpty)
        #expect(await h.scheduler.status().queued == 0)
        await h.finish()
    }

    /// 先到的取消 60 秒后过期（由 tick 清理），过期后同一 id 正常执行。
    @Test func earlyCancelExpires() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 4096)
        await h.scheduler.cancel(id: "r1")
        await h.advance(61)
        await h.submit("r1")
        await drain(h, ["r1"])
        #expect(await h.result("r1")?.success != nil)
        await h.finish()
    }

    /// 先到的取消最多记 256 条，超出时丢最早的。
    @Test func earlyCancelsAreBounded() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 4096)
        for index in 0...256 { await h.scheduler.cancel(id: "c\(index)") }
        #expect(await h.scheduler.earlyCancelCount == 256)
        await h.submit("c256")
        #expect(await h.result("c256")?.failure?.kind == .cancelled)
        await h.submit("c0")
        await drain(h, ["c0"])
        #expect(await h.result("c0")?.success != nil)
        await h.finish()
    }

    @Test func cancelRunningRequestAcknowledged() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 4096)
        let worker = try #require(try await busyWorkers(h, ["r1"]).first)
        await h.submit("r2")
        await h.scheduler.cancel(id: "r1")
        #expect(await worker.received.wait { $0.contains(.cancel(id: "r1")) })
        worker.emitFailed(for: "r1", error: InferenceError(.cancelled, "已取消"))
        #expect(await h.result("r1")?.failure?.kind == .cancelled)
        #expect(await worker.waitForSynthesize(count: 2))
        #expect(worker.synthesizedIDs == ["r1", "r2"])
        #expect(worker.terminateCount == 0)
        try await complete(h, worker)
        #expect(h.launcher.launched.count == 1)
        await h.finish()
    }

    @Test func resultAfterCancelIsStillCancelled() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 4096)
        let worker = try #require(try await busyWorkers(h, ["r1"]).first)
        await h.scheduler.cancel(id: "r1")
        #expect(await worker.received.wait { $0.contains(.cancel(id: "r1")) })
        worker.emitResult(for: "r1")
        #expect(await h.result("r1")?.failure?.kind == .cancelled)
        #expect(worker.terminateCount == 0)
        #expect(await eventually { await h.scheduler.status().workers.first?.state == .idle })
        await h.finish()
    }

    @Test func cancelRunningRequestTimesOut() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 4096)
        let worker = try #require(try await busyWorkers(h, ["r1"]).first)
        await h.scheduler.cancel(id: "r1")
        await h.scheduler.cancel(id: "unknown")
        await h.advance(1.0)
        await h.scheduler.cancel(id: "r1")  // 已在等宽限期：忽略，不刷新截止时间
        await h.advance(0.9)
        #expect(worker.terminateCount == 0)
        #expect(!h.recorder.hasResult("r1"))
        #expect(worker.messages.filter { $0 == .cancel(id: "r1") }.count == 1)

        await h.advance(0.2)
        #expect(worker.terminateCount == 1)
        #expect(await h.result("r1")?.failure?.kind == .cancelled)
        worker.crash()
        #expect(await eventually { await h.scheduler.status().workers.isEmpty })
        #expect(h.launcher.launched.count == 1)

        // 旧请求不重试；新请求由新进程处理。
        await h.submit("r2")
        let second = try #require(await h.launcher.waitForLaunches(2).last)
        _ = await second.waitForLoad()
        second.emitReady()
        #expect(await second.waitForSynthesize(count: 1))
        #expect(second.synthesizedIDs == ["r2"])
        try await complete(h, second)
        await h.finish()
    }

    // MARK: - 崩溃

    @Test func crashRetriedOnce() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 4096)
        let first = try #require(try await busyWorkers(h, ["r1"]).first)
        first.crash()
        let second = try #require(await h.launcher.waitForLaunches(2).last)
        #expect(await second.waitForLoad()?.loadedModel == Self.small)
        second.emitReady()
        #expect(await second.waitForSynthesize(count: 1))
        #expect(second.synthesizedIDs == ["r1"])
        try await complete(h, second)
        #expect(first.terminateCount == 0)
        await h.finish()
    }

    @Test func secondCrashIsWorkerCrashed() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 4096)
        let first = try #require(try await busyWorkers(h, ["r1"]).first)
        first.crash()
        let second = try #require(await h.launcher.waitForLaunches(2).last)
        _ = await second.waitForLoad()
        second.emitReady()
        #expect(await second.waitForSynthesize(count: 1))
        second.crash()
        #expect(await h.result("r1")?.failure?.kind == .workerCrashed)
        #expect(await eventually { await h.scheduler.status().workers.isEmpty })
        #expect(h.launcher.launched.count == 2)
        await h.finish()
    }

    @Test func crashDuringLoadFailsLikeLoadFailed() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 4096)
        await h.submit("r1")
        await h.submit("r2")
        let worker = try #require(await h.launcher.waitForLaunches(1).first)
        _ = await worker.waitForLoad()
        worker.crash()
        #expect(await h.result("r1")?.failure?.kind == .modelLoadFailed)
        #expect(await h.result("r2")?.failure?.kind == .modelLoadFailed)
        #expect(await eventually { await h.scheduler.status().workers.isEmpty })
        #expect(h.launcher.launched.count == 1)
        await h.finish()
    }

    @Test func launchFailureRedispatchesNextHead() async throws {
        // 8192：configure 选 1.7B×1；显式 0.6B 时 0.6B×2。
        let h = try await makeHarness(models: [Self.small, Self.large], limitMB: 8192)
        await h.submit("r0", model: Self.small)
        let old = try #require(await h.launcher.waitForLaunches(1).first)
        _ = await old.waitForLoad()
        old.emitReady()
        #expect(await old.waitForSynthesize(count: 1))
        // r1 要回到 1.7B：旧 0.6B 进程退役，但 3600 + 4600 > 8192，要等它退出。
        // r1 是前台句，排队的同模型后台句 r2 不能越过它。
        await h.submit("r1", foreground: true)
        await h.submit("r2", model: Self.small)
        #expect(await h.scheduler.status().queued == 2)
        #expect(h.launcher.launched.count == 1)

        // 旧进程退出后启动 1.7B 失败 → r1 失败；随即再派发：r2 要 0.6B，启动新进程（不修则无人派发、一直挂起）。
        h.launcher.failNext(1)
        try await complete(h, old)
        #expect(await old.waitForTermination())
        #expect(await h.result("r1")?.failure?.kind == .modelLoadFailed)
        let second = try #require(await h.launcher.waitForLaunches(2).last)
        #expect(second !== old)
        #expect(await second.waitForLoad()?.loadedModel == Self.small)
        second.emitReady()
        #expect(await second.waitForSynthesize(count: 1))
        #expect(second.synthesizedIDs == ["r2"])
        try await complete(h, second)
        await h.finish()
    }

    // MARK: - 预算与模型切换

    @Test func budgetDecreaseStopsExtraWorkers() async throws {
        let h = try await makeHarness(models: [Self.large], limitMB: 32768)
        let workers = try await busyWorkers(h, ["r1", "r2", "r3", "r4"])
        for worker in workers { try await complete(h, worker) }

        let status = await h.configure(8192)
        #expect(status.modelID == Self.large)
        #expect(status.lanes == 1)
        #expect(workers.map(\.terminateCount).reduce(0, +) == 3)
        #expect(await eventually { await h.scheduler.status().workers.count == 1 })

        await h.submit("r5")
        let kept = try #require(workers.first { $0.terminateCount == 0 })
        #expect(await kept.waitForSynthesize(count: 2))
        try await complete(h, kept)
        #expect(h.launcher.launched.count == 4)
        await h.finish()
    }

    @Test func budgetDecreaseLetsBusyWorkerFinish() async throws {
        let h = try await makeHarness(models: [Self.large], limitMB: 32768)
        let workers = try await busyWorkers(h, ["r1", "r2", "r3", "r4"])
        try await complete(h, workers[2])
        try await complete(h, workers[3])

        _ = await h.configure(8192)
        #expect(workers.map(\.terminateCount) == [0, 0, 1, 1])
        #expect(await h.activeWorkers() == 1)
        try await complete(h, workers[1])
        #expect(await workers[1].waitForTermination())
        try await complete(h, workers[0])
        #expect(workers[0].terminateCount == 0)
        await h.finish()
    }

    @Test func modelSwitchWaitsForBusyWorker() async throws {
        let h = try await makeHarness(models: [Self.small, Self.large], limitMB: 8192)
        let old = try #require(try await busyWorkers(h, ["r1"]).first)
        #expect(old.messages.first?.loadedModel == Self.large)

        let status = await h.configure(4096)
        #expect(status.modelID == Self.small)
        #expect(old.terminateCount == 0)
        #expect(status.workers.map(\.state) == [.stopping])

        // stopping 的进程不占通道但占内存：4096 下要等旧进程退出才启动 0.6B 进程。
        await h.submit("r2")
        #expect(h.launcher.launched.count == 1)
        try await complete(h, old)
        #expect(await old.waitForTermination())
        let new = try #require(await h.launcher.waitForLaunches(2).last)
        let dir = try #require(h.directory(Self.small))
        #expect(await new.waitForLoad() == .load(modelDir: dir, modelID: Self.small))
        new.emitReady()
        #expect(await new.waitForSynthesize(count: 1))
        #expect(new.synthesizedIDs == ["r2"])
        try await complete(h, new)
        #expect(await eventually { await h.scheduler.status().workers.count == 1 })
        #expect(h.launcher.aliveAtLaunch.last?.isEmpty == true)  // 4096 档：新进程启动时没有别的进程
        await h.finish()
    }

    @Test func switchNeverExceedsMemoryBudget() async throws {
        let h = try await makeHarness(models: [Self.small, Self.large], limitMB: 8192)
        for i in 1...3 { await h.submit("s\(i)", model: Self.small) }
        let smalls = await h.launcher.waitForLaunches(2)
        try #require(smalls.count == 2)
        for worker in smalls {
            _ = await worker.waitForLoad()
            worker.emitReady()
        }
        for worker in smalls { #expect(await worker.waitForSynthesize(count: 1)) }
        await h.submit("d1")  // 默认 1.7B，排在 s3 后面
        #expect(await h.scheduler.status().queued == 2)

        // 第一个做完接 s3；之后 d1 到队首，两个 0.6B 进程都退役，1.7B 要等两者都退出。
        try await complete(h, smalls[0])
        #expect(await smalls[0].waitForSynthesize(count: 2))
        try await complete(h, smalls[1])
        #expect(await smalls[1].waitForTermination())
        #expect(h.launcher.launched.count == 2)
        try await complete(h, smalls[0])
        #expect(await smalls[0].waitForTermination())

        let large = try #require(await h.launcher.waitForLaunches(3).last)
        #expect(await large.waitForLoad()?.loadedModel == Self.large)
        large.emitReady()
        #expect(await large.waitForSynthesize(count: 1))
        try await complete(h, large)
        #expect(h.launcher.launched.count == 3)
        #expect(budgetViolations(h, limitMB: 8192).isEmpty)
        await h.finish()
    }

    @Test func configureFailureStopsWorkers() async throws {
        let h = try await makeHarness(models: [Self.large], limitMB: 16384)
        let workers = try await busyWorkers(h, ["r1", "r2"])
        try await complete(h, workers[1])

        let missing = h.root.appendingPathComponent("missing").path
        let status = await h.configure(16384, modelsRoot: missing)
        #expect(status.lanes == 0)
        #expect(workers[1].terminateCount == 1)
        #expect(workers[0].terminateCount == 0)
        try await complete(h, workers[0])
        #expect(await workers[0].waitForTermination())
        #expect(await eventually { await h.scheduler.status().workers.isEmpty })
        await h.finish()
    }

    @Test func crashAfterConfigureFailureFailsRequest() async throws {
        let h = try await makeHarness(models: [Self.large], limitMB: 16384)
        let workers = try await busyWorkers(h, ["r1", "r2"])
        try await complete(h, workers[1])

        let missing = h.root.appendingPathComponent("missing").path
        _ = await h.configure(16384, modelsRoot: missing)
        // 两个进程谁先拿到 r1 取决于就绪顺序，按 workers[0] 实际处理的 id 断言。
        let crashedID = try #require(workers[0].synthesizedIDs.last)
        workers[0].crash()
        #expect(await h.result(crashedID)?.failure?.kind == .modelNotFound)
        #expect(await eventually { await h.scheduler.status().workers.isEmpty })
        #expect(h.launcher.launched.count == 2)
        await h.finish()
    }

    // MARK: - 内存压力

    @Test func warningKillsIdleOnly() async throws {
        let h = try await makeHarness(models: [Self.large], limitMB: 32768)
        let workers = try await busyWorkers(h, ["r1", "r2", "r3", "r4"])
        try await complete(h, workers[2])
        try await complete(h, workers[3])

        await h.scheduler.memoryPressure(.warning)
        #expect(workers.map(\.terminateCount) == [0, 0, 1, 1])
        #expect(await h.scheduler.status().lanes == 4)
        try await complete(h, workers[0])
        try await complete(h, workers[1])
        #expect(workers[0].terminateCount == 0 && workers[1].terminateCount == 0)
        await h.finish()
    }

    @Test func criticalLimitsToOneLaneThenRecovers() async throws {
        // 压力恢复窗口短于正常首块期限，避免把压力恢复和合成超时混在一起。
        let h = try await makeHarness(models: [Self.large], limitMB: 32768, pressureRecovery: .seconds(10))
        let workers = try await busyWorkers(h, ["r1", "r2", "r3", "r4"], foreground: true)

        await h.scheduler.memoryPressure(.critical)
        #expect(await h.scheduler.status().lanes == 1)
        #expect(await h.activeWorkers() == 1)
        for i in 5...10 { await h.submit("r\(i)", foreground: true) }
        #expect(h.launcher.launched.count == 4)

        // 4 个都做完：多出来的 3 个结束，只剩 1 个处理新请求。
        for worker in workers { try await complete(h, worker) }
        #expect(workers.map(\.terminateCount) == [0, 1, 1, 1])
        #expect(await workers[0].waitForSynthesize(count: 2))
        #expect(workers[0].synthesizedIDs.last == "r5")

        await h.advance(9)
        #expect(await h.scheduler.status().lanes == 1)
        #expect(h.launcher.launched.count == 4)
        try await complete(h, workers[0])
        #expect(await workers[0].waitForSynthesize(count: 3))

        await h.advance(2)
        #expect(await h.scheduler.status().lanes == 4)
        #expect(await h.launcher.waitForLaunches(7).count == 7)
        #expect(await eventually { await h.activeWorkers() == 4 })
        await drain(h, (5...10).map { "r\($0)" })
        await h.finish()
    }

    @Test func pressureCapIsSeparateFromConfiguredLanes() async throws {
        let h = try await makeHarness(models: [Self.large], limitMB: 32768)
        await h.scheduler.memoryPressure(.critical)
        #expect(await h.configure(16384).lanes == 1)
        await h.advance(200)
        await h.scheduler.memoryPressure(.warning)  // 压力期内再收到事件：刷新恢复时间
        await h.advance(200)
        #expect(await h.scheduler.status().lanes == 1)
        await h.advance(101)
        #expect(await h.scheduler.status().lanes == 3)
        await h.finish()
    }

    // MARK: - 空闲回收

    @Test func idleWorkerReapedAfterTimeout() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 4096)
        let worker = try #require(try await busyWorkers(h, ["r1"]).first)
        try await complete(h, worker)

        await h.advance(599)
        #expect(worker.terminateCount == 0)
        await h.advance(2)
        #expect(worker.terminateCount == 1)
        #expect(await eventually { await h.scheduler.status().workers.isEmpty })

        await h.submit("r2")
        let next = try #require(await h.launcher.waitForLaunches(2).last)
        _ = await next.waitForLoad()
        next.emitReady()
        #expect(await next.waitForSynthesize(count: 1))
        try await complete(h, next)
        await h.finish()
    }
}
