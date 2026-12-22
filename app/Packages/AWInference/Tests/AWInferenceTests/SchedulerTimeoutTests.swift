// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import Testing
import AWInferenceProtocol
import AWWorkerProtocol
@testable import AWInference

extension SchedulerLifecycleTests {
    /// 两个进程错开启动，一个超时不影响另一个；都超时时不能无限补位。
    @Test func staggeredLoadTimeoutIsBounded() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 8192, loadTimeout: .seconds(5))
        await h.submit("a")
        await h.advance(3)
        await h.submit("b")
        let workers = await h.launcher.waitForLaunches(2)
        try #require(workers.count == 2)
        await h.advance(2)
        #expect(workers[0].terminateCount == 1)
        #expect(workers[1].terminateCount == 0)
        #expect(await eventually { await h.scheduler.status().workers.count == 1 })
        #expect(await h.scheduler.status().queued == 2)
        await h.advance(3)
        #expect(workers[1].terminateCount == 1)
        for id in ["a", "b"] {
            let error = try #require(await h.result(id)?.failure)
            #expect(error.kind == .modelLoadFailed && error.message.contains("超时"))
        }
        #expect(h.launcher.launched.count == 2)
        await h.submit("c")
        await drain(h, ["c"])
        #expect(await h.result("c")?.success != nil)
        await h.finish()
    }

    /// 加载用时不计入执行时间，其他通道完成或重新接单不能刷新本通道的截止时间。
    @Test func independentSynthesisDeadlines() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 8192,
                                      loadTimeout: .seconds(10), synthesisTimeout: .seconds(5))
        await h.submit("a")
        await h.advance(8)
        let slow = try #require(h.launcher.launched.first)
        slow.emitReady()
        try #require(await slow.waitForSynthesize(count: 1))
        await h.advance(3)
        await h.submit("b")
        let healthy = try #require(await h.launcher.waitForLaunches(2).last)
        healthy.emitReady()
        try #require(await healthy.waitForSynthesize(count: 1))
        try await complete(h, healthy)
        await h.submit("c")
        try #require(await healthy.waitForSynthesize(count: 2))
        await h.advance(1)
        #expect(!slow.messages.contains(.cancel(id: "a")))
        await h.advance(1)
        #expect(slow.messages.last == .cancel(id: "a"))
        #expect(slow.terminateCount == 0)
        try await complete(h, healthy)
        await h.advance(2)
        #expect(slow.terminateCount == 1)
        try #require(await healthy.waitForSynthesize(count: 3))
        #expect(healthy.synthesizedIDs == ["b", "c", "a"])
        try await complete(h, healthy)
        #expect(healthy.terminateCount == 0)
        await h.finish()
    }

    @Test func timeoutAndLateReplyRetryOnceThenFail() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 4096, synthesisTimeout: .seconds(4))
        let first = try #require(try await busyWorkers(h, ["a"]).first)
        await h.advance(4)
        first.emitResult(for: "a")
        try #require(await first.waitForTermination())
        let second = try #require(await h.launcher.waitForLaunches(2).last)
        second.emitReady()
        try #require(await second.waitForSynthesize(count: 1))
        #expect(second.synthesizedIDs == ["a"])
        await h.advance(4)
        await h.advance(1)
        #expect(second.messages.filter { $0 == .cancel(id: "a") }.count == 1)
        #expect(second.terminateCount == 0)
        await h.advance(1)
        let failure = try #require(await h.result("a")?.failure)
        // 超时单独成类：App 映射成 EngineError.TimedOut，Rust 渲染器不再重试
        #expect(failure.kind == .timedOut && failure.message.contains("超时"))
        #expect(second.terminateCount == 1)
        #expect(h.launcher.launched.count == 2)
        await h.finish()
    }

    /// 即使预算够启动两个进程，单通道也必须等旧进程真正退出。
    @Test func forcedCancellationKeepsLaneUntilExit() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 8192)
        _ = await h.scheduler.configure(ServiceConfig(modelsRoot: h.root.path, memoryLimitMB: 8192, maxLanes: 1))
        let old = try #require(try await busyWorkers(h, ["a"]).first)
        old.delayExit.update { $0 = true }
        await h.submit("b")
        await h.scheduler.cancel(id: "a")
        await h.advance(2)
        old.emitResult(for: "a")
        old.emitLoadFailed()
        await h.advance(10)
        #expect(old.terminateCount == 1)
        #expect(h.launcher.launched.count == 1)
        #expect(await h.scheduler.status().queued == 1)
        #expect(!h.recorder.hasResult("a"))
        old.crash(status: 9)
        #expect(await h.result("a")?.failure?.kind == .cancelled)
        let replacement = try #require(await h.launcher.waitForLaunches(2).last)
        replacement.emitReady()
        try #require(await replacement.waitForSynthesize(count: 1))
        #expect(replacement.synthesizedIDs == ["b"])
        try await complete(h, replacement)
        await h.finish()
    }

    @Test func crashThenTimeoutSharesRetryBudget() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 4096, synthesisTimeout: .seconds(5))
        let original = try #require(try await busyWorkers(h, ["a"]).first)
        original.crash()
        let replacement = try #require(await h.launcher.waitForLaunches(2).last)
        replacement.emitReady()
        try #require(await replacement.waitForSynthesize(count: 1))
        await h.advance(5)
        replacement.emitFailed(for: "a", error: InferenceError(.cancelled, "已取消"))
        #expect(await h.result("a")?.failure?.kind == .timedOut)
        #expect(h.launcher.launched.count == 2)
        #expect(replacement.terminateCount == 1)
        await h.finish()
    }

    @Test func cancelDuringTimeoutSuppressesRetryWithoutExtendingGrace() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 4096, synthesisTimeout: .seconds(5))
        let worker = try #require(try await busyWorkers(h, ["a"]).first)
        await h.advance(5)
        await h.advance(1)
        await h.scheduler.cancel(id: "a")
        await h.advance(1)
        #expect(worker.messages.filter { $0 == .cancel(id: "a") }.count == 1)
        #expect(worker.terminateCount == 1)
        #expect(await h.result("a")?.failure?.kind == .cancelled)
        #expect(h.launcher.launched.count == 1)
        await h.finish()
    }
}
