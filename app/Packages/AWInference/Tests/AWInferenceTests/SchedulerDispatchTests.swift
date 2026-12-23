// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import Testing
import AWInferenceProtocol
import AWWorkerProtocol
@testable import AWInference

typealias SubmitResult = Result<SynthesisOutput, InferenceError>

struct SchedulerDispatchTests {
    static let small = ModelID.qwen3CustomVoice0_6B
    static let large = ModelID.qwen3CustomVoice1_7B

    struct Fixture {
        let scheduler: Scheduler
        let launcher: FakeLauncher
        let root: URL

        func cleanup() { try? FileManager.default.removeItem(at: root) }

        func directory(_ id: ModelID) -> String? {
            ModelCatalog(root: root).find(id)?.directory.path
        }

        /// 在独立任务里提交，并等它进入队列（保证先进先出的测试顺序确定）。
        func submitQueued(_ request: SynthesisRequest, expectQueued: Int) async -> Task<SubmitResult, Never> {
            let task = Task { [scheduler] in await scheduler.submit(request) }
            let queued = await eventually { await scheduler.status().queued >= expectQueued }
            #expect(queued, "请求 \(request.id) 未进入队列")
            return task
        }
    }

    func makeFixture(models: [ModelID], limitMB: Int, configure: Bool = true,
                     maxLanes: Int = 4) async throws -> Fixture {
        let root = try TestModels.makeRoot()
        for id in models { try TestModels.install(id, in: root) }
        let launcher = FakeLauncher()
        let scheduler = Scheduler(launcher: launcher)
        if configure {
            _ = await scheduler.configure(ServiceConfig(modelsRoot: root.path, memoryLimitMB: limitMB, maxLanes: maxLanes))
        }
        return Fixture(scheduler: scheduler, launcher: launcher, root: root)
    }

    func request(_ id: String, voice: String = "vivian", language: String = "chinese",
                 model: ModelID? = nil) -> SynthesisRequest {
        SynthesisRequest(id: id, text: "你好 \(id)", voice: voice, language: language, seed: 7, model: model)
    }

    @Test func submitBeforeConfigureIsInvalid() async throws {
        let f = try await makeFixture(models: [Self.small], limitMB: 4096, configure: false)
        defer { f.cleanup() }
        let result = await f.scheduler.submit(request("r1"))
        #expect(result.failure?.kind == .invalidRequest)
        #expect(result.failure?.message == "尚未 configure")
        #expect(f.launcher.launched.isEmpty)
    }

    @Test func configureWith4096Uses0_6BOneLane() async throws {
        let f = try await makeFixture(models: [Self.small, Self.large], limitMB: 4096)
        defer { f.cleanup() }
        let status = await f.scheduler.status()
        #expect(status.configured)
        #expect(status.lanes == 1)
        #expect(status.modelID == Self.small)
        #expect(status.degradedReason == nil)
    }

    @Test func startsUpToLanesWorkersOnDemand() async throws {
        let f = try await makeFixture(models: [Self.large], limitMB: 32768)
        defer { f.cleanup() }
        var tasks: [Task<SubmitResult, Never>] = []
        for i in 1...6 { tasks.append(await f.submitQueued(request("r\(i)"), expectQueued: i)) }

        let workers = await f.launcher.waitForLaunches(4)
        #expect(workers.count == 4)
        let dir = try #require(f.directory(Self.large))
        for worker in workers {
            #expect(await worker.waitForLoad() == .load(modelDir: dir, modelID: Self.large))
            #expect(worker.messages.count == 1)
            worker.emitReady()
        }
        for worker in workers { #expect(await worker.waitForSynthesize(count: 1)) }
        #expect(workers.allSatisfy { $0.synthesizedIDs.count == 1 })
        #expect(await f.scheduler.status().queued == 2)
        #expect(f.launcher.launched.count == 4)

        // 收尾：逐个完成，剩下 2 个会被派发出去。
        for worker in workers { worker.emitResult(for: worker.synthesizedIDs[0], model: Self.large) }
        let all = await eventually { workers.reduce(0) { $0 + $1.synthesizedIDs.count } == 6 }
        #expect(all)
        for worker in workers where worker.synthesizedIDs.count == 2 {
            worker.emitResult(for: worker.synthesizedIDs[1], model: Self.large)
        }
        for task in tasks { #expect(await task.value.success != nil) }
    }

    @Test func fifoOrderAcrossSingleLane() async throws {
        let f = try await makeFixture(models: [Self.small], limitMB: 4096)
        defer { f.cleanup() }
        var tasks: [Task<SubmitResult, Never>] = []
        for i in 1...3 { tasks.append(await f.submitQueued(request("r\(i)"), expectQueued: i)) }
        let worker = try #require(await f.launcher.waitForLaunches(1).first)
        worker.emitReady()
        for n in 1...3 {
            #expect(await worker.waitForSynthesize(count: n))
            worker.emitResult(for: "r\(n)")
        }
        #expect(worker.synthesizedIDs == ["r1", "r2", "r3"])
        for task in tasks { #expect(await task.value.success != nil) }
        #expect(f.launcher.launched.count == 1)
    }

    @Test func resultResumesCaller() async throws {
        let f = try await makeFixture(models: [Self.small], limitMB: 4096)
        defer { f.cleanup() }
        let task = await f.submitQueued(request("r1", voice: "Vivian"), expectQueued: 1)
        let worker = try #require(await f.launcher.waitForLaunches(1).first)
        worker.emitReady()
        #expect(await worker.waitForSynthesize(count: 1))
        let job = WorkerJob(id: "r1", text: "你好 r1", voice: "vivian", language: "chinese", seed: 7)
        #expect(worker.messages.last == .synthesize(job))

        let pcm = Data((0..<64).map { UInt8($0) })
        worker.emitResult(for: "r1", pcm: pcm, peakMB: 3333)
        let output = try #require(await task.value.success)
        #expect(output.pcm == pcm)
        #expect(output.metadata.workerPeakMemoryMB == 3333)
        let status = await f.scheduler.status()
        #expect(status.workers == [WorkerStatus(pid: worker.pid, modelID: Self.small, state: .idle, peakMemoryMB: 3333)])
        #expect(status.queued == 0)
    }

    @Test func failedReturnsErrorUnchanged() async throws {
        let f = try await makeFixture(models: [Self.small], limitMB: 4096)
        defer { f.cleanup() }
        let task = await f.submitQueued(request("r1"), expectQueued: 1)
        let worker = try #require(await f.launcher.waitForLaunches(1).first)
        worker.emitReady()
        #expect(await worker.waitForSynthesize(count: 1))
        let error = InferenceError(.synthesisFailed, "显存不足")
        worker.emitFailed(for: "r1", error: error)
        #expect(await task.value.failure == error)
    }

    @Test func unsupportedVoiceRejectedWithoutLaunching() async throws {
        let f = try await makeFixture(models: [Self.small], limitMB: 4096)
        defer { f.cleanup() }
        let result = await f.scheduler.submit(request("r1", voice: "nobody"))
        #expect(result.failure?.kind == .unsupportedVoice)
        #expect(result.failure?.message.contains("ryan, vivian") == true)
        #expect(f.launcher.launched.count == 0)
        #expect(await f.scheduler.status().queued == 0)
    }

    @Test func unsupportedLanguage() async throws {
        let f = try await makeFixture(models: [Self.small], limitMB: 4096)
        defer { f.cleanup() }
        let result = await f.scheduler.submit(request("r1", language: "klingon"))
        #expect(result.failure?.kind == .unsupportedLanguage)
        #expect(result.failure?.message.contains("chinese, english") == true)
        #expect(f.launcher.launched.count == 0)
    }

    @Test func explicitMissingModelIsNotFound() async throws {
        let f = try await makeFixture(models: [Self.small], limitMB: 4096)
        defer { f.cleanup() }
        let result = await f.scheduler.submit(request("r1", model: Self.large))
        #expect(result.failure?.kind == .modelNotFound)
        #expect(f.launcher.launched.count == 0)
    }

    @Test func loadFailedFailsQueuedRequests() async throws {
        let f = try await makeFixture(models: [Self.small], limitMB: 4096)
        defer { f.cleanup() }
        var tasks: [Task<SubmitResult, Never>] = []
        for i in 1...3 { tasks.append(await f.submitQueued(request("r\(i)"), expectQueued: i)) }
        let worker = try #require(await f.launcher.waitForLaunches(1).first)
        worker.emitLoadFailed("权重损坏")
        for task in tasks {
            let failure = await task.value.failure
            #expect(failure?.kind == .modelLoadFailed)
            #expect(failure?.message.contains("权重损坏") == true)
        }
        #expect(worker.terminateCount == 1)
        #expect(await f.scheduler.status().queued == 0)
        #expect(f.launcher.launched.count == 1)
    }

    @Test func degradedStatusShown() async throws {
        let f = try await makeFixture(models: [Self.small], limitMB: 32768, maxLanes: MemoryBudget.defaultMaxLanes)
        defer { f.cleanup() }
        let status = await f.scheduler.status()
        #expect(status.modelID == Self.small)
        #expect(status.degradedReason != nil)
        #expect(status.lanes == 2)
    }

    @Test func configuredMaxLanesLimitsLanes() async throws {
        for (maxLanes, expected) in [(1, 1), (3, 3), (4, 4)] {
            let f = try await makeFixture(models: [Self.large], limitMB: 32768, maxLanes: maxLanes)
            defer { f.cleanup() }
            #expect(await f.scheduler.status().lanes == expected)
        }
    }

    @Test func configureFailureIsReportedOnSubmit() async throws {
        let f = try await makeFixture(models: [], limitMB: 4096)
        defer { f.cleanup() }
        let status = await f.scheduler.status()
        #expect(status.configured)
        #expect(status.lanes == 0)
        #expect(status.modelID == nil)
        let result = await f.scheduler.submit(request("r1"))
        #expect(result.failure?.kind == .modelNotFound)
    }

    /// 外置盘晚挂载：configure 时找不到模型，之后模型出现，submit 应重新识别并成功。
    @Test func configureFailureRecoversWhenModelAppears() async throws {
        let f = try await makeFixture(models: [], limitMB: 4096)
        defer { f.cleanup() }
        #expect(await f.scheduler.submit(request("r0")).failure?.kind == .modelNotFound)

        try TestModels.install(Self.small, in: f.root)
        let task = Task { [scheduler = f.scheduler] in await scheduler.submit(request("r1")) }
        let worker = try #require(await f.launcher.waitForLaunches(1).first)
        #expect(worker.messages.first?.loadedModel == Self.small)
        worker.emitReady()
        #expect(await worker.waitForSynthesize(count: 1))
        worker.emitResult(for: "r1")
        #expect(await task.value.success != nil)
        let status = await f.scheduler.status()
        #expect(status.modelID == Self.small)
        #expect(status.lanes == 1)
    }

    @Test func configureModelChangeIsNotRevertedByQueuedRequests() async throws {
        let f = try await makeFixture(models: [Self.small, Self.large], limitMB: 4096)
        defer { f.cleanup() }
        let first = await f.submitQueued(request("r1"), expectQueued: 1)
        let old = try #require(await f.launcher.waitForLaunches(1).first)
        old.emitReady()
        #expect(await old.waitForSynthesize(count: 1))
        let second = await f.submitQueued(request("r2"), expectQueued: 1)

        let status = await f.scheduler.configure(ServiceConfig(modelsRoot: f.root.path, memoryLimitMB: 8192))
        try #require(status.modelID == Self.large)
        #expect(status.lanes == 1)
        #expect(status.queued == 1)
        #expect(f.launcher.launched.count == 1)
        #expect(status.workers.first?.state == .stopping)

        // 旧模型的忙进程做完后结束，排队请求交给新启动的 1.7B 进程。
        old.emitResult(for: "r1")
        #expect(await first.value.success != nil)
        try #require(await old.waitForTermination())
        let launched = await f.launcher.waitForLaunches(2)
        #expect(launched.count == 2)
        let fresh = launched[1]
        let dir = try #require(f.directory(Self.large))
        try #require(await fresh.waitForLoad() == .load(modelDir: dir, modelID: Self.large))
        #expect(await f.scheduler.status().modelID == Self.large)

        fresh.emitReady()
        try #require(await fresh.waitForSynthesize(count: 1))
        #expect(fresh.synthesizedIDs == ["r2"])
        fresh.emitResult(for: "r2", model: Self.large)
        #expect(await second.value.success != nil)
        #expect(old.synthesizedIDs == ["r1"])
    }

    @Test func defaultRequestAfterExplicitReturnsToConfiguredModel() async throws {
        let f = try await makeFixture(models: [Self.small, Self.large], limitMB: 8192)
        defer { f.cleanup() }
        let first = await f.submitQueued(request("r1", model: Self.small), expectQueued: 0)
        let old = try #require(await f.launcher.waitForLaunches(1).first)
        try #require(await old.waitForLoad()?.loadedModel == Self.small)
        let switched = await f.scheduler.status()
        #expect(switched.modelID == Self.small)
        #expect(switched.lanes == 2)
        old.emitReady()
        try #require(await old.waitForSynthesize(count: 1))
        let second = await f.submitQueued(request("r2"), expectQueued: 1)

        old.emitResult(for: "r1")
        #expect(await first.value.success != nil)
        try #require(await old.waitForTermination())
        let fresh = try #require(await f.launcher.waitForLaunches(2).last)
        try #require(await fresh.waitForLoad()?.loadedModel == Self.large)
        let restored = await f.scheduler.status()
        #expect(restored.modelID == Self.large)
        #expect(restored.lanes == 1)

        fresh.emitReady()
        try #require(await fresh.waitForSynthesize(count: 1))
        fresh.emitResult(for: "r2", model: Self.large)
        #expect(await second.value.success?.metadata.modelID == Self.large)
    }

    @Test func explicitModelSwitches() async throws {
        let f = try await makeFixture(models: [Self.small, Self.large], limitMB: 8192)
        defer { f.cleanup() }
        let first = await f.submitQueued(request("r1", model: Self.small), expectQueued: 1)
        let old = try #require(await f.launcher.waitForLaunches(1).first)
        old.emitReady()
        #expect(await old.waitForSynthesize(count: 1))
        old.emitResult(for: "r1")
        #expect(await first.value.success != nil)

        let second = Task { [scheduler = f.scheduler, req = request("r2", model: Self.large)] in
            await scheduler.submit(req)
        }
        let launched = await f.launcher.waitForLaunches(2)
        #expect(launched.count == 2)
        #expect(await old.waitForTermination())
        #expect(old.terminateCount == 1)
        let fresh = launched[1]
        let dir = try #require(f.directory(Self.large))
        #expect(await fresh.waitForLoad() == .load(modelDir: dir, modelID: Self.large))
        #expect(await f.scheduler.status().modelID == Self.large)

        fresh.emitReady()
        #expect(await fresh.waitForSynthesize(count: 1))
        fresh.emitResult(for: "r2", model: Self.large)
        #expect(await second.value.success?.metadata.modelID == Self.large)
    }
}

/// 等条件成立（让出执行权，不 sleep）；超时返回 false。
func eventually(timeout: Duration = .seconds(2), _ condition: @Sendable () async -> Bool) async -> Bool {
    let deadline = ContinuousClock.now + timeout
    while ContinuousClock.now < deadline {
        if await condition() { return true }
        await Task.yield()
    }
    return false
}

extension Result {
    var success: Success? { if case .success(let value) = self { value } else { nil } }
    var failure: Failure? { if case .failure(let error) = self { error } else { nil } }
}

extension SchedulerToWorker {
    var loadedModel: ModelID? { if case .load(_, let id) = self { id } else { nil } }
}
