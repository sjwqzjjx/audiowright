// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import Testing
import AWInferenceProtocol
import AWWorkerProtocol
@testable import AWInference

extension Scheduler {
    /// 测试用：请求还没回复（排队中或执行中）。
    func isPending(_ id: String) -> Bool { pending[id] != nil }
    /// 测试用：记着的先到取消条数。
    var earlyCancelCount: Int { earlyCancels.count }
}

extension SchedulerLifecycleTests {
    struct Harness {
        let scheduler: Scheduler
        let launcher: FakeLauncher
        let clock: FakeClock
        let recorder: OnceRecorder
        let root: URL

        /// 在独立任务里提交，等它进入调度者（或已经有结果）。
        func submit(_ id: String, model: ModelID? = nil, foreground: Bool = false) async {
            let request = SynthesisRequest(id: id, text: "你好 \(id)", voice: "vivian", language: "chinese",
                                           seed: 7, model: model, foreground: foreground)
            await submit(request)
        }

        func submit(_ request: SynthesisRequest) async {
            let id = request.id
            recorder.track(id)
            Task { [scheduler, recorder] in recorder.record(id, await scheduler.submit(request)) }
            let entered = await eventually { [scheduler, recorder] in
                await scheduler.isPending(id) || recorder.hasResult(id)
            }
            #expect(entered, "请求 \(id) 未进入调度者")
        }

        func result(_ id: String) async -> SubmitResult? { await recorder.result(id) }

        func configure(_ limitMB: Int, modelsRoot: String? = nil) async -> ServiceStatus {
            await scheduler.configure(ServiceConfig(modelsRoot: modelsRoot ?? root.path, memoryLimitMB: limitMB, maxLanes: 4))
        }

        /// 推进假时钟并 tick。
        func advance(_ seconds: Double) async {
            clock.advance(.seconds(seconds))
            await scheduler.tick()
        }

        func directory(_ id: ModelID) -> String? { ModelCatalog(root: root).find(id)?.directory.path }

        /// 未被结束的工作进程数（stopping 的不算）。
        func activeWorkers() async -> Int {
            await scheduler.status().workers.filter { $0.state != .stopping }.count
        }

        /// 收尾断言：队列为空，每个提交恰好一个结果。
        func finish() async {
            #expect(await recorder.allExactlyOnce(), "有请求没有结果或结果不止一个")
            #expect(await scheduler.status().queued == 0)
            try? FileManager.default.removeItem(at: root)
        }
    }

    func makeHarness(models: [ModelID], limitMB: Int, loadTimeout: Duration = .seconds(120),
                     synthesisTimeout: Duration = .seconds(300), firstAudioTimeout: Duration = .seconds(60),
                     pressureRecovery: Duration = .seconds(300),
                     currentPressure: @escaping @Sendable () -> MemoryPressureLevel? = { nil }) async throws -> Harness {
        let root = try TestModels.makeRoot()
        for id in models { try TestModels.install(id, in: root) }
        let launcher = FakeLauncher()
        let clock = FakeClock()
        let scheduler = Scheduler(launcher: launcher, now: { clock.now }, currentPressure: currentPressure,
                                  pressureRecovery: pressureRecovery, loadTimeout: loadTimeout,
                                  synthesisTimeout: synthesisTimeout, firstAudioTimeout: firstAudioTimeout)
        let harness = Harness(scheduler: scheduler, launcher: launcher, clock: clock, recorder: OnceRecorder(), root: root)
        _ = await harness.configure(limitMB)
        return harness
    }

    /// 提交 ids，等对应数量的进程启动、就绪并各自拿到一个请求；返回按启动顺序的进程。
    func busyWorkers(_ h: Harness, _ ids: [String], foreground: Bool = false) async throws -> [FakeWorker] {
        for id in ids { await h.submit(id, foreground: foreground) }
        let workers = await h.launcher.waitForLaunches(ids.count)
        try #require(workers.count == ids.count)
        for worker in workers {
            _ = await worker.waitForLoad()
            worker.emitReady()
        }
        for worker in workers { try #require(await worker.waitForSynthesize(count: 1)) }
        return workers
    }

    /// 让进程完成手上的请求并等结果。
    func complete(_ h: Harness, _ worker: FakeWorker) async throws {
        let id = try #require(worker.synthesizedIDs.last)
        worker.emitResult(for: id)
        #expect(await h.result(id)?.success != nil)
    }

    /// 反复给进程发 ready 和 result，直到 ids 都有结果。
    func drain(_ h: Harness, _ ids: [String]) async {
        let readied = Observed<Set<Int32>>([])
        let answered = Observed<Set<String>>([])
        let done = await eventually {
            for worker in h.launcher.launched {
                if !readied.current.contains(worker.pid), worker.messages.first?.loadedModel != nil {
                    readied.update { $0.insert(worker.pid) }
                    worker.emitReady()
                }
                for id in worker.synthesizedIDs where !answered.current.contains(id) {
                    answered.update { $0.insert(id) }
                    worker.emitResult(for: id)
                }
            }
            return ids.allSatisfy { h.recorder.hasResult($0) }
        }
        #expect(done, "未能处理完全部请求")
    }

    /// 每次启动时：当时未退出进程的估算峰值 + 新进程的估算峰值超过上限的，返回其启动序号。
    func budgetViolations(_ h: Harness, limitMB: Int) -> [Int] {
        let launched = h.launcher.launched
        return h.launcher.aliveAtLaunch.enumerated().compactMap { index, alive in
            let peak = { (w: FakeWorker) in w.messages.first?.loadedModel.map(MemoryBudget.estimatedPeakMB) ?? 0 }
            let total = alive.reduce(0) { $0 + peak($1) } + peak(launched[index])
            return total > limitMB ? index : nil
        }
    }
}
