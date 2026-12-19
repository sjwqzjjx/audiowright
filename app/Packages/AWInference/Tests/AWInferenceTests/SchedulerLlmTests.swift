// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import Testing
import AWInferenceProtocol
import AWWorkerProtocol
@testable import AWInference

typealias LlmResult = Result<LlmOutput, InferenceError>

extension Scheduler {
    /// 测试用：LLM 请求还没回复。
    func isLlmPending(_ id: String) -> Bool { llmPending[id] != nil }
}

struct SchedulerLlmTests {
    static let small = ModelID.qwen3CustomVoice0_6B

    struct H {
        let scheduler: Scheduler
        let tts: FakeLauncher
        let llm: FakeLauncher
        let log: LaunchLog
        let clock: FakeClock
        let root: URL

        func cleanup() { try? FileManager.default.removeItem(at: root) }

        func submitTts(_ id: String) async -> Task<SubmitResult, Never> {
            let request = SynthesisRequest(id: id, text: "你好 \(id)", voice: "vivian", language: "chinese", seed: 7)
            let task = Task { [scheduler] in await scheduler.submit(request) }
            let entered = await eventually { [scheduler] in await scheduler.isPending(id) }
            #expect(entered, "TTS \(id) 未进入调度者")
            return task
        }

        func submitLlm(_ id: String, user: String = "你好", model: LlmModelID? = nil) async -> Task<LlmResult, Never> {
            let request = LlmRequest(id: id, system: "系统", user: user, schemaJSON: #"{"type":"object"}"#,
                                     maxTokens: 64, temperature: 0.3, seed: 1, model: model)
            let task = Task { [scheduler] in await scheduler.submitLlm(request) }
            let entered = await eventually { [scheduler] in await scheduler.isLlmPending(id) }
            #expect(entered, "LLM \(id) 未进入调度者")
            return task
        }

        /// 等第 n 个 LLM 进程启动、收到 loadLlm，发 ready。
        func readyLlm(_ n: Int) async throws -> FakeWorker {
            let workers = await llm.waitForLaunches(n)
            let worker = try #require(workers.count >= n ? workers[n - 1] : nil)
            _ = await worker.waitForLoad()
            worker.emitReady(voices: [], languages: [])
            return worker
        }

        func readyTts(_ n: Int) async throws -> FakeWorker {
            let workers = await tts.waitForLaunches(n)
            let worker = try #require(workers.count >= n ? workers[n - 1] : nil)
            _ = await worker.waitForLoad()
            worker.emitReady()
            return worker
        }

        func status() async -> ServiceStatus { await scheduler.status() }
    }

    func make(limitMB: Int, llmModels: [LlmModelID] = [.qwen3_1_7B, .qwen3_4B], withLlmLauncher: Bool = true,
              configure: Bool = true, deferExit: Bool = false) async throws -> H {
        let root = try TestModels.makeRoot()
        try TestModels.install(Self.small, in: root)
        for id in llmModels { try TestModels.installLlm(id, in: root) }
        let log = LaunchLog()
        let tts = FakeLauncher(kind: "tts", log: log, pidBase: 1000, deferExit: deferExit)
        let llm = FakeLauncher(kind: "llm", log: log, pidBase: 5000, deferExit: deferExit)
        let clock = FakeClock()
        let scheduler = Scheduler(launcher: tts, llmLauncher: withLlmLauncher ? llm : nil, now: { clock.now })
        if configure {
            _ = await scheduler.configure(ServiceConfig(modelsRoot: root.path, memoryLimitMB: limitMB, maxLanes: 4))
        }
        return H(scheduler: scheduler, tts: tts, llm: llm, log: log, clock: clock, root: root)
    }

    // MARK: - 基本

    @Test func llmCompletesOnIdleService() async throws {
        let h = try await make(limitMB: 4096); defer { h.cleanup() }
        let task = await h.submitLlm("l1")
        let worker = try await h.readyLlm(1)
        guard case .loadLlm(let dir, let id) = worker.messages.first else { Issue.record("首条应为 loadLlm"); return }
        #expect(id == .qwen3_1_7B)
        #expect(dir == ModelCatalog(root: h.root).findLlm(.qwen3_1_7B)?.directory.path)
        #expect(await worker.waitForComplete(count: 1))
        guard case .complete(let job) = worker.messages.last else { Issue.record("应收到 complete"); return }
        #expect(job.schemaJSON == #"{"type":"object"}"#)
        worker.emitCompleted(for: "l1", text: #"{"名字":"甲"}"#)
        let output = try #require(await task.value.success)
        #expect(output.text == #"{"名字":"甲"}"#)
        #expect(output.metadata.modelID == .qwen3_1_7B)
        #expect(h.tts.launched.isEmpty)
    }

    @Test func llmBeforeConfigureIsInvalid() async throws {
        let h = try await make(limitMB: 4096, configure: false); defer { h.cleanup() }
        let r = await h.scheduler.submitLlm(LlmRequest(id: "x", system: "", user: "u", schemaJSON: "{}",
                                                       maxTokens: 8, temperature: 0, seed: 0))
        #expect(r.failure?.kind == .invalidRequest)
    }

    @Test func llmWithoutLauncherIsUnavailable() async throws {
        let h = try await make(limitMB: 4096, withLlmLauncher: false); defer { h.cleanup() }
        let r = await h.scheduler.submitLlm(LlmRequest(id: "x", system: "", user: "u", schemaJSON: "{}",
                                                       maxTokens: 8, temperature: 0, seed: 0))
        #expect(r.failure?.kind == .serviceUnavailable)
        #expect(r.failure?.message == "推理服务包内缺少 aw-llm-worker")
    }

    @Test func llmInvalidRequestIsRejected() async throws {
        let h = try await make(limitMB: 4096); defer { h.cleanup() }
        let r = await h.scheduler.submitLlm(LlmRequest(id: "x", system: "", user: "u", schemaJSON: "{}",
                                                       maxTokens: 0, temperature: 0, seed: 0))
        #expect(r.failure?.kind == .invalidRequest)
        #expect(h.llm.launched.isEmpty)
    }

    @Test func llmMissingModelDoesNotBreakTts() async throws {
        let h = try await make(limitMB: 4096, llmModels: []); defer { h.cleanup() }
        let status = await h.status()
        #expect(status.modelID == Self.small)
        #expect(status.llmModelID == nil)
        let r = await h.scheduler.submitLlm(LlmRequest(id: "x", system: "", user: "u", schemaJSON: "{}",
                                                       maxTokens: 8, temperature: 0, seed: 0))
        #expect(r.failure?.kind == .modelNotFound)
        let task = await h.submitTts("t1")
        let worker = try await h.readyTts(1)
        #expect(await worker.waitForSynthesize(count: 1))
        worker.emitResult(for: "t1")
        #expect(await task.value.success != nil)
    }

    @Test func statusReportsLlmWorker() async throws {
        let h = try await make(limitMB: 16384); defer { h.cleanup() }
        #expect(await h.status().llmModelID == .qwen3_4B)
        let task = await h.submitLlm("l1")
        let worker = try await h.readyLlm(1)
        #expect(await worker.waitForComplete(count: 1))
        let busy = await h.status().llmWorker
        #expect(busy == LlmWorkerStatus(pid: worker.pid, modelID: .qwen3_4B, state: .busy))
        worker.emitCompleted(for: "l1", model: .qwen3_4B, peakMB: 3100)
        _ = await task.value
        let idle = await h.status().llmWorker
        #expect(idle == LlmWorkerStatus(pid: worker.pid, modelID: .qwen3_4B, state: .idle, peakMemoryMB: 3100))
    }

    @Test func llmDegradedReasonIsReported() async throws {
        let h = try await make(limitMB: 4096, llmModels: [.qwen3_4B]); defer { h.cleanup() }
        let status = await h.status()
        #expect(status.llmModelID == .qwen3_4B)
        #expect(status.llmDegradedReason == "缺少 1.7B 模型，已改用 4B")
    }

    // MARK: - 互斥与共存

    @Test func llmCoexistsWhenBudgetAllows() async throws {
        let h = try await make(limitMB: 32768); defer { h.cleanup() }
        let t = await h.submitTts("t1")
        let ttsWorker = try await h.readyTts(1)
        #expect(await ttsWorker.waitForSynthesize(count: 1))
        let l = await h.submitLlm("l1")
        let llmWorker = try await h.readyLlm(1)
        #expect(await llmWorker.waitForComplete(count: 1))
        #expect(!ttsWorker.hasExited)
        #expect(h.log.hasOverlap)
        llmWorker.emitCompleted(for: "l1", model: .qwen3_4B)
        ttsWorker.emitResult(for: "t1")
        #expect(await l.value.success != nil)
        #expect(await t.value.success != nil)
    }

    @Test func llmUnloadsIdleTtsWhenBudgetTight() async throws {
        let h = try await make(limitMB: 4096); defer { h.cleanup() }
        let t = await h.submitTts("t1")
        let ttsWorker = try await h.readyTts(1)
        #expect(await ttsWorker.waitForSynthesize(count: 1))
        ttsWorker.emitResult(for: "t1")
        _ = await t.value
        let l = await h.submitLlm("l1")
        #expect(await ttsWorker.waitForTermination())
        let llmWorker = try await h.readyLlm(1)
        #expect(await llmWorker.waitForComplete(count: 1))
        llmWorker.emitCompleted(for: "l1")
        #expect(await l.value.success != nil)
        #expect(!h.log.hasOverlap)
    }

    @Test func llmWaitsForBusyTtsThenUnloadsIt() async throws {
        let h = try await make(limitMB: 4096); defer { h.cleanup() }
        let t1 = await h.submitTts("t1")
        let ttsWorker = try await h.readyTts(1)
        #expect(await ttsWorker.waitForSynthesize(count: 1))
        let l = await h.submitLlm("l1")
        let t2 = await h.submitTts("t2")   // 比 LLM 晚到：不能插队
        try await Task.sleep(for: .milliseconds(50))
        #expect(h.llm.launched.isEmpty)
        #expect(ttsWorker.terminateCount == 0)

        ttsWorker.emitResult(for: "t1")
        #expect(await t1.value.success != nil)
        #expect(await ttsWorker.waitForTermination())
        #expect(ttsWorker.synthesizedIDs == ["t1"], "t2 不能派给要卸载的 TTS 进程")
        let llmWorker = try await h.readyLlm(1)
        #expect(await llmWorker.waitForComplete(count: 1))
        #expect(h.tts.launched.count == 1)
        llmWorker.emitCompleted(for: "l1")
        #expect(await l.value.success != nil)

        // LLM 做完空闲：轮到 t2，卸载 LLM 后再起 TTS
        #expect(await llmWorker.waitForTermination())
        let second = try await h.readyTts(2)
        #expect(await second.waitForSynthesize(count: 1))
        second.emitResult(for: "t2")
        #expect(await t2.value.success != nil)
        #expect(!h.log.hasOverlap)
    }

    @Test func ttsUnloadsIdleLlmWhenBudgetTight() async throws {
        let h = try await make(limitMB: 4096); defer { h.cleanup() }
        let l = await h.submitLlm("l1")
        let llmWorker = try await h.readyLlm(1)
        #expect(await llmWorker.waitForComplete(count: 1))
        llmWorker.emitCompleted(for: "l1")
        _ = await l.value
        let t = await h.submitTts("t1")
        #expect(await llmWorker.waitForTermination())
        let ttsWorker = try await h.readyTts(1)
        #expect(await ttsWorker.waitForSynthesize(count: 1))
        ttsWorker.emitResult(for: "t1")
        #expect(await t.value.success != nil)
        #expect(!h.log.hasOverlap)
    }

    @Test func alternatingSequenceNeverOverlaps() async throws {
        let h = try await make(limitMB: 4096); defer { h.cleanup() }
        for round in 1...2 {
            let l = await h.submitLlm("l\(round)")
            let lw = try await h.readyLlm(round)
            #expect(await lw.waitForComplete(count: 1))
            lw.emitCompleted(for: "l\(round)")
            #expect(await l.value.success != nil)
            let t = await h.submitTts("t\(round)")
            let tw = try await h.readyTts(round)
            #expect(await tw.waitForSynthesize(count: 1))
            tw.emitResult(for: "t\(round)")
            #expect(await t.value.success != nil)
        }
        #expect(h.log.entries.map(\.kind) == ["llm", "tts", "llm", "tts"])
        #expect(!h.log.hasOverlap)
    }

    /// 8 GB 档位的核心不变量：terminate 之后、进程真正退出（.exited）之前，内存还没释放，另一类进程不得启动。
    @Test func llmWaitsForTtsExitNotJustTerminate() async throws {
        let h = try await make(limitMB: 4096, deferExit: true); defer { h.cleanup() }
        let t = await h.submitTts("t1")
        let ttsWorker = try await h.readyTts(1)
        #expect(await ttsWorker.waitForSynthesize(count: 1))
        ttsWorker.emitResult(for: "t1")
        _ = await t.value
        let l = await h.submitLlm("l1")
        #expect(await ttsWorker.waitForTermination())
        try await Task.sleep(for: .milliseconds(50))
        await h.scheduler.tick()
        #expect(h.llm.launched.isEmpty, "TTS 进程还没退出就启动了 LLM")
        ttsWorker.finishExit()
        let llmWorker = try await h.readyLlm(1)
        #expect(await llmWorker.waitForComplete(count: 1))
        llmWorker.emitCompleted(for: "l1")
        #expect(await l.value.success != nil)
        #expect(!h.log.hasOverlap)
    }

    @Test func ttsWaitsForLlmExitNotJustTerminate() async throws {
        let h = try await make(limitMB: 4096, deferExit: true); defer { h.cleanup() }
        let l = await h.submitLlm("l1")
        let llmWorker = try await h.readyLlm(1)
        #expect(await llmWorker.waitForComplete(count: 1))
        llmWorker.emitCompleted(for: "l1")
        _ = await l.value
        let t = await h.submitTts("t1")
        #expect(await llmWorker.waitForTermination())
        try await Task.sleep(for: .milliseconds(50))
        await h.scheduler.tick()
        #expect(h.tts.launched.isEmpty, "LLM 进程还没退出就启动了 TTS")
        llmWorker.finishExit()
        let ttsWorker = try await h.readyTts(1)
        #expect(await ttsWorker.waitForSynthesize(count: 1))
        ttsWorker.emitResult(for: "t1")
        #expect(await t.value.success != nil)
        #expect(!h.log.hasOverlap)
    }

    /// 忙的 TTS 进程做完那句后被结束，在它真正退出前 LLM 仍不得启动。
    @Test func llmWaitsForBusyTtsExit() async throws {
        let h = try await make(limitMB: 4096, deferExit: true); defer { h.cleanup() }
        let t = await h.submitTts("t1")
        let ttsWorker = try await h.readyTts(1)
        #expect(await ttsWorker.waitForSynthesize(count: 1))
        let l = await h.submitLlm("l1")
        ttsWorker.emitResult(for: "t1")
        _ = await t.value
        #expect(await ttsWorker.waitForTermination())
        try await Task.sleep(for: .milliseconds(50))
        #expect(h.llm.launched.isEmpty)
        ttsWorker.finishExit()
        let llmWorker = try await h.readyLlm(1)
        #expect(await llmWorker.waitForComplete(count: 1))
        llmWorker.emitCompleted(for: "l1")
        #expect(await l.value.success != nil)
    }

    // MARK: - 取消

    @Test func llmCancelQueuedAndRunning() async throws {
        let h = try await make(limitMB: 4096); defer { h.cleanup() }
        let running = await h.submitLlm("l1")
        let queued = await h.submitLlm("l2")
        let worker = try await h.readyLlm(1)
        #expect(await worker.waitForComplete(count: 1))
        await h.scheduler.cancel(id: "l2")
        #expect(await queued.value.failure?.kind == .cancelled)
        await h.scheduler.cancel(id: "l1")
        #expect(await worker.received.wait { $0.contains(.cancel(id: "l1")) })
        worker.emitFailed(for: "l1", error: InferenceError(.cancelled, "已取消"))
        #expect(await running.value.failure?.kind == .cancelled)
        #expect(worker.terminateCount == 0)
        #expect(await h.status().llmQueued == 0)
    }

    @Test func llmCancelTimeoutKillsWorker() async throws {
        let h = try await make(limitMB: 4096); defer { h.cleanup() }
        let task = await h.submitLlm("l1")
        let worker = try await h.readyLlm(1)
        #expect(await worker.waitForComplete(count: 1))
        await h.scheduler.cancel(id: "l1")
        h.clock.advance(.seconds(3))
        await h.scheduler.tick()
        #expect(await task.value.failure?.kind == .cancelled)
        #expect(await worker.waitForTermination())
    }

    @Test func llmEarlyCancelIsHonoured() async throws {
        let h = try await make(limitMB: 4096); defer { h.cleanup() }
        await h.scheduler.cancel(id: "early")
        let r = await h.scheduler.submitLlm(LlmRequest(id: "early", system: "", user: "u", schemaJSON: "{}",
                                                       maxTokens: 8, temperature: 0, seed: 0))
        #expect(r.failure?.kind == .cancelled)
    }

    // MARK: - 崩溃与加载失败

    @Test func llmCrashRetriedOnce() async throws {
        let h = try await make(limitMB: 4096); defer { h.cleanup() }
        let task = await h.submitLlm("l1")
        let first = try await h.readyLlm(1)
        #expect(await first.waitForComplete(count: 1))
        first.crash()
        let second = try await h.readyLlm(2)
        #expect(await second.waitForComplete(count: 1))
        second.emitCompleted(for: "l1")
        #expect(await task.value.success != nil)
    }

    @Test func llmCrashTwiceFails() async throws {
        let h = try await make(limitMB: 4096); defer { h.cleanup() }
        let task = await h.submitLlm("l1")
        let first = try await h.readyLlm(1)
        #expect(await first.waitForComplete(count: 1))
        first.crash()
        let second = try await h.readyLlm(2)
        #expect(await second.waitForComplete(count: 1))
        second.crash()
        #expect(await task.value.failure?.kind == .workerCrashed)
    }

    @Test func llmLoadFailedFailsQueued() async throws {
        let h = try await make(limitMB: 4096); defer { h.cleanup() }
        let a = await h.submitLlm("l1")
        let b = await h.submitLlm("l2")
        let worker = try #require(await h.llm.waitForLaunches(1).first)
        _ = await worker.waitForLoad()
        worker.emitLoadFailed("坏模型")
        #expect(await a.value.failure?.kind == .modelLoadFailed)
        #expect(await b.value.failure?.kind == .modelLoadFailed)
        #expect(await worker.waitForTermination())
    }

    @Test func llmCrashWhileLoadingFailsQueued() async throws {
        let h = try await make(limitMB: 4096); defer { h.cleanup() }
        let a = await h.submitLlm("l1")
        let worker = try #require(await h.llm.waitForLaunches(1).first)
        _ = await worker.waitForLoad()
        worker.crash()
        #expect(await a.value.failure?.kind == .modelLoadFailed)
    }

    // MARK: - 回收、压力、换模型

    @Test func idleLlmIsReaped() async throws {
        let h = try await make(limitMB: 4096); defer { h.cleanup() }
        let task = await h.submitLlm("l1")
        let worker = try await h.readyLlm(1)
        #expect(await worker.waitForComplete(count: 1))
        worker.emitCompleted(for: "l1")
        _ = await task.value
        h.clock.advance(.seconds(601))
        await h.scheduler.tick()
        #expect(await worker.waitForTermination())
        let gone = await eventually { await h.status().llmWorker == nil }
        #expect(gone)
    }

    @Test func pressureStopsIdleLlm() async throws {
        let h = try await make(limitMB: 4096); defer { h.cleanup() }
        let task = await h.submitLlm("l1")
        let worker = try await h.readyLlm(1)
        #expect(await worker.waitForComplete(count: 1))
        worker.emitCompleted(for: "l1")
        _ = await task.value
        await h.scheduler.memoryPressure(.warning)
        #expect(await worker.waitForTermination())
    }

    @Test func explicitLlmModelSwitchesWorker() async throws {
        let h = try await make(limitMB: 4096); defer { h.cleanup() }
        let a = await h.submitLlm("l1")
        let first = try await h.readyLlm(1)
        #expect(await first.waitForComplete(count: 1))
        first.emitCompleted(for: "l1")
        _ = await a.value
        let b = await h.submitLlm("l2", model: .qwen3_4B)
        #expect(await first.waitForTermination())
        let second = try await h.readyLlm(2)
        guard case .loadLlm(_, let id) = second.messages.first else { Issue.record("应为 loadLlm"); return }
        #expect(id == .qwen3_4B)
        #expect(await second.waitForComplete(count: 1))
        second.emitCompleted(for: "l2", model: .qwen3_4B)
        #expect(await b.value.success?.metadata.modelID == .qwen3_4B)
    }

    @Test func duplicateIdAcrossKindsIsRejected() async throws {
        let h = try await make(limitMB: 4096); defer { h.cleanup() }
        _ = await h.submitLlm("same")
        let r = await h.scheduler.submit(SynthesisRequest(id: "same", text: "你好", voice: "vivian",
                                                          language: "chinese", seed: 1))
        #expect(r.failure?.kind == .invalidRequest)
    }
}
