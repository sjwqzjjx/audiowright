// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import Testing
import AWInferenceProtocol
import AWWorkerProtocol
@testable import AWInference

/// 预设旁白与克隆角色混用时的进程并存、按模型成组，以及内存压力下的恢复节奏。
extension SchedulerLifecycleTests {
    func clone(_ id: String, foreground: Bool = false) -> SynthesisRequest {
        SynthesisRequest(id: id, text: "你好 \(id)", voice: "", language: "chinese", seed: 7,
                         referencePCM: Data(count: 24_000 * 4), referenceText: "参考", foreground: foreground)
    }

    private func submitAlternating(_ h: Harness, _ count: Int, inFlight: Int) async {
        for i in 0..<count {
            if i.isMultiple(of: 2) { await h.submit("s\(i)") } else { await h.submit(clone("s\(i)")) }
            if i >= inFlight - 1 { await drain(h, ["s\(i - inFlight + 1)"]) }
        }
        await drain(h, (0..<count).map { "s\($0)" })
    }

    @Test func mixedModelsStayLoadedWhenBudgetAllows() async throws {
        let h = try await makeHarness(models: [Self.large, .base17B], limitMB: 32_768)
        await submitAlternating(h, 10, inFlight: 2)
        #expect(h.launcher.launched.count == 2)
        #expect(budgetViolations(h, limitMB: 32_768 - MemoryBudget.playbackReserveMB).isEmpty)
        await h.finish()
    }

    /// 放不下两个模型：排队里同模型的句子连着做，但每批有上限，另一个模型不会一直等。
    @Test func lowBudgetGroupsQueuedSentencesByModelWithACap() async throws {
        let h = try await makeHarness(models: [Self.large, .base17B], limitMB: 8192)
        let ids = (0..<24).map { "s\($0)" }
        for (i, id) in ids.enumerated() {
            if i.isMultiple(of: 2) { await h.submit(id) } else { await h.submit(clone(id)) }
        }
        await drain(h, ids)
        #expect(h.launcher.launched.count <= 4)
        #expect((h.launcher.launched.first?.synthesizedIDs.count ?? 0) <= 9)
        #expect(budgetViolations(h, limitMB: 8192 - MemoryBudget.playbackReserveMB).isEmpty)
        await h.finish()
    }

    @Test func groupingNeverDelaysForeground() async throws {
        let h = try await makeHarness(models: [Self.large, .base17B], limitMB: 8192)
        let old = try #require(try await busyWorkers(h, ["a0"]).first)
        for i in 1...4 { await h.submit("a\(i)") }
        await h.submit(clone("play", foreground: true))
        try await complete(h, old)
        #expect(await old.waitForTermination())
        #expect(old.synthesizedIDs == ["a0"])
        let next = try #require(await h.launcher.waitForLaunches(2).last)
        #expect(await next.waitForLoad()?.loadedModel == .base17B)
        await drain(h, ["play", "a1", "a2", "a3", "a4"])
        await h.finish()
    }

    @Test func criticalLetsRunningBackgroundSentenceFinish() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 4096)
        let worker = try #require(try await busyWorkers(h, ["book"]).first)
        await h.submit("next")
        await h.scheduler.memoryPressure(.critical)
        await h.advance(3)
        #expect(worker.terminateCount == 0)
        #expect(!worker.messages.contains(.cancel(id: "book")))
        try await complete(h, worker)
        // 做完这句就让出内存，后台的下一句等恢复。
        #expect(await worker.waitForTermination())
        #expect(h.launcher.launched.count == 1)
        await h.scheduler.memoryPressure(.normal)
        #expect(h.launcher.launched.count == 1)
        await h.advance(20)
        await drain(h, ["next"])
        #expect(h.launcher.launched.count == 2)
        await h.finish()
    }

    /// 一加载就触发 critical：有限次重试后明确报错并停下，不再循环。
    @Test func repeatedCriticalWhileLoadingStopsWithExplicitError() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 4096)
        await h.submit("book")
        for round in 1...3 {
            try #require(await h.launcher.waitForLaunches(round).count == round)
            await h.scheduler.memoryPressure(.critical)
            await h.advance(3)
            await h.scheduler.memoryPressure(.normal)
            await h.advance(301)
        }
        let failure = await h.result("book")?.failure
        #expect(failure?.kind == .serviceUnavailable)
        #expect(failure?.message.hasPrefix("内存不足") == true)
        #expect(h.launcher.launched.count == 3)
        // 用户重试时重新开始
        await h.submit("again")
        await drain(h, ["again"])
        #expect(await h.result("again")?.success != nil)
        await h.finish()
    }

    /// 前台要的是另一个模型、内存又放不下：只有这时才中断后台句，且同一句最多被中断两次。
    @Test func criticalInterruptsBackgroundOnlyForForegroundThatNeedsMemory() async throws {
        let h = try await makeHarness(models: [Self.small, .base06B], limitMB: 4096)
        let worker = try #require(try await busyWorkers(h, ["book"]).first)
        await h.scheduler.memoryPressure(.critical)
        #expect(!worker.messages.contains(.cancel(id: "book")))
        await h.submit(clone("play", foreground: true))
        #expect(worker.messages.last == .cancel(id: "book"))
        worker.emitFailed(for: "book", error: InferenceError(.cancelled, "已暂停"))
        #expect(await worker.waitForTermination())
        await drain(h, ["play"])
        #expect(!h.recorder.hasResult("book"))
        await h.scheduler.memoryPressure(.normal)
        await h.advance(301)
        let resumed = try #require(await h.launcher.waitForLaunches(3).last)
        resumed.emitReady()
        try #require(await resumed.waitForSynthesize(count: 1))
        try await complete(h, resumed)
        await h.finish()
    }

    /// 内存状态在同一句期间来回跳：没有丢掉任何工作，不能当成“没有进展”停下后台。
    @Test func pressureFlappingDuringOneSentenceDoesNotStopBackground() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 4096)
        let worker = try #require(try await busyWorkers(h, ["long"]).first)
        await h.submit("next")
        for _ in 1...5 {
            await h.scheduler.memoryPressure(.critical)
            await h.scheduler.memoryPressure(.warning)
        }
        #expect(!h.recorder.hasResult("next"))
        try await complete(h, worker)
        await h.scheduler.memoryPressure(.normal)
        // 整段抖动只算一次压力，恢复后按最短的冷却继续
        await h.advance(16)
        await drain(h, ["next"])
        #expect(await h.result("next")?.success != nil)
        await h.finish()
    }

    /// 连续三次加载到一半被压力打断，后台停下。
    func stoppedByPressure(currentPressure: @escaping @Sendable () -> MemoryPressureLevel? = { nil }) async throws -> Harness {
        let h = try await makeHarness(models: [Self.small], limitMB: 4096, currentPressure: currentPressure)
        await h.submit("book")
        for round in 1...3 {
            // 等上一个进程退出、新的开始加载，再打断
            try #require(await h.launcher.waitForLaunches(round).count == round)
            #expect(!h.recorder.hasResult("book"))
            await h.scheduler.memoryPressure(.critical)
            guard round < 3 else { break }
            await h.scheduler.memoryPressure(.normal)
            await h.advance(61)
        }
        #expect(await h.result("book")?.failure?.kind == .serviceUnavailable)
        return h
    }

    /// 系统已恢复：用户点重试立即开始，不等冷却。
    @Test func retryAfterRecoveryStartsImmediately() async throws {
        let h = try await stoppedByPressure()
        await h.scheduler.memoryPressure(.normal)
        await h.submit("retry")
        await drain(h, ["retry"])
        #expect(await h.result("retry")?.success != nil)
        await h.finish()
    }

    /// 系统没有通知恢复：重试时主动查一次。仍是 critical 就继续拒绝，已缓解就开始。
    @Test func retryAsksTheSystemWhenNoRecoveryWasReported() async throws {
        let level = Observed<MemoryPressureLevel?>(.critical)
        let h = try await stoppedByPressure(currentPressure: { level.current })
        await h.submit("still")
        #expect(await h.result("still")?.failure?.message.hasPrefix("内存不足") == true)
        level.update { $0 = .warning }
        await h.submit("retry")
        await drain(h, ["retry"])
        #expect(await h.result("retry")?.success != nil)
        #expect(await h.scheduler.status().pausedReason == nil)
        await h.finish()
    }

    /// 前台反复插队时，同一句最多被中断两次，第三次等它做完。
    @Test func sameSentenceIsInterruptedAtMostTwice() async throws {
        let h = try await makeHarness(models: [Self.small, .base06B], limitMB: 4096)
        await h.submit("book")
        for round in 1...2 {
            let worker = try #require(await h.launcher.waitForLaunches(round * 2 - 1).last)
            worker.emitReady()
            try #require(await worker.waitForSynthesize(count: 1))
            await h.scheduler.memoryPressure(.critical)
            await h.submit(clone("play\(round)", foreground: true))
            #expect(worker.messages.last == .cancel(id: "book"))
            worker.emitFailed(for: "book", error: InferenceError(.cancelled, "已暂停"))
            await drain(h, ["play\(round)"])
            await h.scheduler.memoryPressure(.normal)
            await h.advance(301)
        }
        let last = try #require(await h.launcher.waitForLaunches(5).last)
        last.emitReady()
        try #require(await last.waitForSynthesize(count: 1))
        await h.scheduler.memoryPressure(.critical)
        await h.submit(clone("play3", foreground: true))
        #expect(!last.messages.contains(.cancel(id: "book")))
        try await complete(h, last)
        await drain(h, ["play3"])
        await h.finish()
    }

    /// 内存够放两个模型，压力期也只留一个进程：换模型前先结束另一个。
    @Test func onlyOneProcessStaysDuringPressure() async throws {
        let h = try await makeHarness(models: [Self.large, .base17B], limitMB: 32_768)
        await h.scheduler.memoryPressure(.critical)
        await h.submit("narrator", foreground: true)
        await drain(h, ["narrator"])
        await h.submit(clone("role", foreground: true))
        await drain(h, ["role"])
        #expect(h.launcher.launched.count == 2)
        #expect(h.launcher.launched[0].terminateCount == 1)
        #expect(h.launcher.aliveAtLaunch.last?.isEmpty == true)
        await h.finish()
    }

    /// 第二个通道反复加载被打断，但另一句后台一直在做：仍有进展，不能停下后台。
    @Test func interruptedLoadsDoNotCountWhileAnotherSentenceIsRunning() async throws {
        let h = try await makeHarness(models: [Self.large], limitMB: 32_768, synthesisTimeout: .seconds(3_000),
                                      firstAudioTimeout: .seconds(3_000))
        // 超时按字数估算，长文字才能在几次冷却期间一直做着
        await h.submit(SynthesisRequest(id: "long", text: String(repeating: "长", count: 2_000), voice: "vivian",
                                        language: "chinese", seed: 7, model: nil))
        let worker = try #require(await h.launcher.waitForLaunches(1).first)
        _ = await worker.waitForLoad()
        worker.emitReady()
        try #require(await worker.waitForSynthesize(count: 1))
        await h.submit("next")
        // 冷却逐次加倍；总时长要短于正在做的那句的期限（约 60 秒）
        for (round, cooldown) in [(1, 16.0), (2, 31.0), (3, 0.0)] {
            try #require(await h.launcher.waitForLaunches(round + 1).count == round + 1)
            await h.scheduler.memoryPressure(.critical)
            #expect(await h.launcher.launched[round].waitForTermination())
            await h.scheduler.memoryPressure(.normal)
            await h.advance(cooldown)
        }
        #expect(!h.recorder.hasResult("next"))
        worker.emitResult(for: "long")
        #expect(await h.result("long")?.success != nil)
        await h.advance(61)
        await drain(h, ["next"])
        #expect(await h.result("next")?.success != nil)
        await h.finish()
    }

    /// 做完一句后重新计次：之前白做的两次不再算数。
    @Test func finishingASentenceResetsTheInterruptionCount() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 4096)
        func interruptLoads(from first: Int, count: Int) async throws {
            for round in first..<(first + count) {
                try #require(await h.launcher.waitForLaunches(round).count == round)
                await h.scheduler.memoryPressure(.critical)
                await h.scheduler.memoryPressure(.normal)
                await h.advance(61)
            }
        }
        await h.submit("a")
        try await interruptLoads(from: 1, count: 2)
        let third = try #require(await h.launcher.waitForLaunches(3).last)
        third.emitReady()
        try #require(await third.waitForSynthesize(count: 1))
        await h.scheduler.memoryPressure(.critical)
        try await complete(h, third)
        #expect(await third.waitForTermination())
        await h.scheduler.memoryPressure(.normal)
        await h.submit("b")
        await h.advance(61)
        try await interruptLoads(from: 4, count: 2)
        #expect(!h.recorder.hasResult("b"))
        await drain(h, ["b"])
        #expect(await h.result("b")?.success != nil)
        await h.finish()
    }
}
