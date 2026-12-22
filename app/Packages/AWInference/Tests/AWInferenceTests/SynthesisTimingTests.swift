// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import Testing
import AWInferenceProtocol
import AWWorkerProtocol
@testable import AWInference

struct SynthesisTimingTests {
    @Test func historyAndLengthStayWithinLimits() {
        var history = SynthesisTiming()
        let start = ContinuousClock.now
        func plan(_ count: Int) -> SynthesisTiming.Attempt {
            history.attempt(at: start, length: count, firstLimit: .seconds(60), limit: .seconds(300))
        }
        let cold = plan(100)
        #expect(cold.firstDeadline > plan(5).firstDeadline)
        #expect(cold.endDeadline > plan(5).endDeadline)
        #expect(plan(2000).firstDeadline == start + .seconds(60))
        #expect(plan(2000).endDeadline == start + .seconds(300))
        var sample = cold
        sample.firstAudio = start + .seconds(1)
        for _ in 0..<30 { history.record(sample, length: 100, end: start + .seconds(5)) }
        #expect(plan(100).endDeadline < cold.endDeadline)
        #expect(plan(1).firstDeadline == start + .seconds(10))
        #expect(plan(1).endDeadline == start + .seconds(30))
        sample.firstAudio = start + .seconds(15)
        for _ in 0..<10 { history.record(sample, length: 100, end: start + .seconds(110)) }
        #expect(plan(100).endDeadline > cold.endDeadline)
        #expect(plan(100).firstDeadline > cold.firstDeadline)
    }

    /// 空闲时学到的快速度：多通道争用时按忙碌通道数放宽，样本也按当时的通道数换算回单通道。
    @Test func busyLanesWidenDeadlines() {
        var history = SynthesisTiming()
        let start = ContinuousClock.now
        var sample = history.attempt(at: start, length: 100, firstLimit: .seconds(600), limit: .seconds(3600))
        sample.firstAudio = start + .seconds(1)
        for _ in 0..<30 { history.record(sample, length: 100, end: start + .seconds(5)) }
        let idle = history.attempt(at: start, length: 200, firstLimit: .seconds(600), limit: .seconds(3600))
        let busy = history.attempt(at: start, length: 200, firstLimit: .seconds(600), limit: .seconds(3600),
                                   busyLanes: 3)
        #expect(busy.contention == 3)
        #expect(busy.endDeadline - start > (idle.endDeadline - start) * 2)
        // 争用时测得的慢样本换算回单通道后，空闲估计不被拉慢
        var contended = history.attempt(at: start, length: 100, firstLimit: .seconds(600), limit: .seconds(3600),
                                        busyLanes: 2)
        contended.firstAudio = start + .seconds(2)
        for _ in 0..<30 { history.record(contended, length: 100, end: start + .seconds(10)) }
        let after = history.attempt(at: start, length: 200, firstLimit: .seconds(600), limit: .seconds(3600))
        let drift = abs((after.endDeadline - start) / .seconds(1) - (idle.endDeadline - start) / .seconds(1))
        #expect(drift < 0.5)
    }

    /// 超时后放宽（×2，有上限），成功后逐步收回。
    @Test func timeoutsRelaxEstimateWithCap() {
        var history = SynthesisTiming()
        let start = ContinuousClock.now
        func plan() -> SynthesisTiming.Attempt {
            history.attempt(at: start, length: 400, firstLimit: .seconds(10_000), limit: .seconds(100_000))
        }
        var sample = plan()
        sample.firstAudio = start + .seconds(1)
        for _ in 0..<30 { history.record(sample, length: 100, end: start + .seconds(5)) }
        let learned = plan()
        history.recordTimeout(at: start)
        #expect(history.slack == 2)
        #expect(plan().endDeadline > learned.endDeadline)
        for i in 1...10 { history.recordTimeout(at: start + SynthesisTiming.relaxCooldown * Double(i)) }
        #expect(history.slack == SynthesisTiming.maxSlack)
        let capped = plan()
        for _ in 0..<20 { history.record(sample, length: 100, end: start + .seconds(5)) }
        #expect(history.slack == 1)
        #expect(plan().endDeadline < capped.endDeadline)
    }
}

extension SynthesisTimingTests {
    /// 同一拍里多路同时超时（同一次变慢）只放宽一次，冷却期过后再超时才继续放宽。
    @Test func simultaneousTimeoutsRelaxOnce() {
        var history = SynthesisTiming()
        let start = ContinuousClock.now
        for _ in 0..<3 { history.recordTimeout(at: start) }
        #expect(history.slack == 2)
        history.recordTimeout(at: start + SynthesisTiming.relaxCooldown / 2)
        #expect(history.slack == 2)
        history.recordTimeout(at: start + SynthesisTiming.relaxCooldown)
        #expect(history.slack == 4)
    }
}

extension SchedulerLifecycleTests {
    @Test func slowFirstAudioDoesNotBlockHealthyLane() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 8192, synthesisTimeout: .seconds(12),
                                      firstAudioTimeout: .seconds(3))
        let slow = try #require(try await busyWorkers(h, ["a"]).first)
        await h.submit("b")
        let healthy = try #require(await h.launcher.waitForLaunches(2).last)
        healthy.emitReady()
        try #require(await healthy.waitForSynthesize(count: 1))
        await h.advance(2)
        healthy.emit(.firstAudio(id: "b"))
        try #require(await eventually { await h.scheduler.workers[1]?.timing?.firstAudio != nil })
        await h.advance(1)
        #expect(slow.messages.last == .cancel(id: "a"))
        slow.emit(.firstAudio(id: "a"))
        try await complete(h, healthy)
        await h.submit("c")
        try #require(await healthy.waitForSynthesize(count: 2))
        await h.advance(2)
        #expect(slow.terminateCount == 1)
        try await complete(h, healthy)
        try #require(await healthy.waitForSynthesize(count: 3))
        #expect(healthy.synthesizedIDs == ["b", "c", "a"])
        try await complete(h, healthy)
        #expect(healthy.terminateCount == 0)
        await h.finish()
    }

    @Test func duplicateFirstAudioCannotExtendSentenceOrCancellation() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 4096, synthesisTimeout: .seconds(8),
                                      firstAudioTimeout: .seconds(3))
        let first = try #require(try await busyWorkers(h, ["a"]).first)
        await h.advance(2)
        first.emit(.firstAudio(id: "a"))
        try #require(await eventually { await h.scheduler.workers[0]?.timing?.firstAudio != nil })
        await h.advance(5)
        first.emit(.firstAudio(id: "a"))
        #expect(!first.messages.contains(.cancel(id: "a")))
        await h.advance(1)
        #expect(first.messages.last == .cancel(id: "a"))
        first.emitResult(for: "a")
        let retry = try #require(await h.launcher.waitForLaunches(2).last)
        retry.emitReady()
        try #require(await retry.waitForSynthesize(count: 1))
        // 不推进 tick，迟到的首块和结果本身也必须触发过期检查。
        h.clock.advance(.seconds(3))
        retry.emit(.firstAudio(id: "a"))
        retry.emitResult(for: "a")
        let error = try #require(await h.result("a")?.failure)
        #expect(error.kind == .timedOut && error.message.contains("首音频块"))
        #expect(h.launcher.launched.count == 2)
        // 超时的尝试不当作速度样本，只把估计放宽
        let speeds = await h.scheduler.speeds
        #expect(speeds.values.flatMap(\.values).allSatisfy { $0.slack > 1 })
        await h.finish()
    }

    @Test func onlySuccessfulFirstAudioTrainsNextAttempt() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 4096)
        let worker = try #require(try await busyWorkers(h, ["a"]).first)
        let cold = try #require(await h.scheduler.workers[0]?.timing)
        await h.advance(1)
        worker.emit(.firstAudio(id: "a"))
        try await complete(h, worker)
        await h.submit("b")
        try #require(await worker.waitForSynthesize(count: 2))
        let warm = try #require(await h.scheduler.workers[0]?.timing)
        #expect(warm.firstDeadline - warm.start < cold.firstDeadline - cold.start)
        #expect(warm.endDeadline - warm.start < cold.endDeadline - cold.start)
        try await complete(h, worker)
        await h.finish()
    }
}

extension SynthesisTimingTests {
    /// 用本地工作进程确认 MLX 真实解码会先通知首块，随后才发送完整 PCM。
    @Test(.enabled(if: ProcessInfo.processInfo.environment["AW_TIMING_WORKER"] != nil))
    func realFirstAudioBeforeResult() async throws {
        var env = ProcessInfo.processInfo.environment
        env["HF_HUB_OFFLINE"] = "1"
        let executable = URL(fileURLWithPath: try #require(env["AW_TIMING_WORKER"]))
        let root = URL(fileURLWithPath: try #require(env["AW_MODELS_DIR"]))
        let model = try #require(ModelCatalog(root: root).find(.qwen3CustomVoice0_6B))
        let worker = try ProcessWorkerLauncher(executable: executable, environment: env).launch()
        defer { worker.terminate() }
        let reader = EventReader(worker.events)
        worker.send(.load(modelDir: model.directory.path, modelID: model.id))
        let ready = await reader.wait(timeout: .seconds(60)) { _ in true }
        guard case .message(.ready, _)? = ready else {
            Issue.record("本地合成模型未就绪")
            return
        }
        worker.send(.synthesize(WorkerJob(id: "本地", text: "今天的风有点大，我们还是早点回家吧。",
                                         voice: "vivian", language: "chinese", seed: 7)))
        let result = await reader.wait(timeout: .seconds(90)) {
            if case .message(.result, _) = $0 { return true }
            if case .message(.failed, _) = $0 { return true }
            if case .exited = $0 { return true }
            return false
        }
        guard case .message(.result("本地", _), let pcm)? = result else {
            Issue.record("本地合成未返回音频")
            return
        }
        #expect(!pcm.isEmpty)
        #expect(reader.events.count == 3)
        #expect(reader.events.dropFirst().first == .message(.firstAudio(id: "本地"), payload: Data()))
    }
}
