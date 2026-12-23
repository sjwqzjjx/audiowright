// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import Testing
import AWInferenceProtocol
import AWWorkerProtocol
@testable import AWInference

extension SchedulerLifecycleTests {
    @Test func playbackSpaceSurvivesLanePlanning() {
        #expect(MemoryBudget.lanes(limitMB: 9200, for: Self.large) == 1)
        #expect(MemoryBudget.plan(limitMB: 4600, requested: nil).modelID == Self.small)
    }

    @Test func cancelledLoadReturnsBudgetOnlyAfterExit() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 4096)
        await h.submit("load")
        let worker = try #require(h.launcher.launched.first)
        worker.delayExit.update { $0 = true }
        await h.scheduler.cancel(id: "load")
        #expect(await h.result("load")?.failure?.kind == .cancelled)
        #expect(worker.terminateCount == 1)
        await h.submit("next")
        #expect(h.launcher.launched.count == 1)
        worker.crash()
        await drain(h, ["next"])
        #expect(await h.result("next")?.success != nil)
        await h.finish()
    }

    @Test func foregroundPassesQueueAndSurvivesPressure() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 4096, pressureRecovery: .seconds(10))
        await h.submit("queued")
        await h.submit("play", foreground: true)
        let worker = try #require(h.launcher.launched.first)
        worker.emitReady()
        try #require(await worker.waitForSynthesize(count: 1))
        #expect(worker.synthesizedIDs == ["play"])
        await h.scheduler.memoryPressure(.critical)
        #expect(!worker.messages.contains(.cancel(id: "play")))
        try await complete(h, worker)
        #expect(worker.synthesizedIDs == ["play"])
        await h.submit("next", foreground: true)
        try #require(await worker.waitForSynthesize(count: 2))
        #expect(worker.synthesizedIDs.last == "next")
        try await complete(h, worker)
        await h.advance(11)
        await drain(h, ["queued"])
        await h.finish()
    }

    @Test func userCancelDuringPressureWinsAndWaitsForExit() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 4096)
        let worker = try #require(try await busyWorkers(h, ["book"]).first)
        worker.delayExit.update { $0 = true }
        await h.scheduler.memoryPressure(.critical)
        await h.submit("play", foreground: true)
        await h.scheduler.cancel(id: "book")
        #expect(worker.messages.filter { $0 == .cancel(id: "book") }.count == 1)
        await h.advance(3)
        #expect(worker.terminateCount == 1)
        #expect(h.launcher.launched.count == 1)
        #expect(!h.recorder.hasResult("book"))
        worker.crash()
        #expect(await h.result("book")?.failure?.kind == .cancelled)
        await drain(h, ["play"])
        #expect(await h.result("play")?.success != nil)
        await h.finish()
    }

    @Test func explicitOverBudgetFailsBeforeLaunching() async throws {
        let h = try await makeHarness(models: [Self.small, Self.large], limitMB: 4096)
        await h.submit("tooBig", model: Self.large)
        #expect(await h.result("tooBig")?.failure?.kind == .invalidRequest)
        #expect(h.launcher.launched.isEmpty)
        await h.finish()
    }

    @Test func voiceRoutesAndFallbackReachWorker() async throws {
        let pcm = Data(repeating: 0x3d, count: 96_000)
        for (limit, models, expected) in [
            (4096, [ModelID.base06B, .base17B], ModelID.base06B),
            (8192, [.base06B, .base17B], .base17B),
            (8192, [Self.large, .base06B], .base06B),
            (4096, [.voiceDesign17B], .voiceDesign17B)
        ] {
            let h = try await makeHarness(models: models, limitMB: limit)
            let design = expected == .voiceDesign17B
            let request = SynthesisRequest(id: "mode", text: "你好", voice: "", language: "chinese", seed: 1,
                                           referencePCM: design ? nil : pcm, referenceText: design ? nil : "参考",
                                           designPrompt: design ? "温暖的旁白" : nil)
            await h.submit(request)
            let worker = try #require(h.launcher.launched.first)
            #expect(await worker.waitForLoad()?.loadedModel == expected)
            worker.emitReady()
            try #require(await worker.waitForSynthesize(count: 1))
            guard case .synthesize(let job) = worker.messages.last else {
                Issue.record("没有派发合成请求")
                return
            }
            #expect(job.referencePCM == request.referencePCM)
            #expect(job.referenceText == request.referenceText)
            #expect(job.designPrompt == request.designPrompt)
            worker.emitResult(for: "mode", model: expected)
            #expect(await h.result("mode")?.success?.metadata.modelID == expected)
            await h.finish()
        }
    }

    @Test func invalidVoiceRoutesNeverLaunch() async throws {
        let h = try await makeHarness(models: [Self.small, .base06B, .voiceDesign17B], limitMB: 4096)
        await h.submit("noReference", model: .base06B)
        await h.submit(SynthesisRequest(id: "wrong", text: "你好", voice: "vivian", language: "chinese",
                                        seed: 1, model: Self.small, designPrompt: "温和"))
        await h.submit(SynthesisRequest(id: "language", text: "你好", voice: "", language: "unknown",
                                        seed: 1, designPrompt: "温和"))
        #expect(await h.result("noReference")?.failure?.kind == .invalidRequest)
        #expect(await h.result("wrong")?.failure?.kind == .invalidRequest)
        #expect(await h.result("language")?.failure?.kind == .unsupportedLanguage)
        #expect(h.launcher.launched.isEmpty)
        await h.finish()
    }

    /// 前台已经有自己的进程：后台句不中断，做完后进程让位，后台下一句等冷却结束。
    @Test func pressureKeepsForegroundLaneAndRetiresBackgroundAfterItsSentence() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 8192)
        let background = try #require(try await busyWorkers(h, ["book"]).first)
        await h.submit("preview", foreground: true)
        let foreground = try #require(h.launcher.launched.last)
        foreground.emitReady()
        try #require(await foreground.waitForSynthesize(count: 1))
        await h.submit("later")
        await h.scheduler.memoryPressure(.critical)
        #expect(!background.messages.contains(.cancel(id: "book")))
        #expect(!foreground.messages.contains(.cancel(id: "preview")))
        try await complete(h, background)
        try #require(await background.waitForTermination())
        try await complete(h, foreground)
        #expect(foreground.terminateCount == 0)
        #expect(!h.recorder.hasResult("later"))
        #expect(await h.scheduler.status().pausedReason != nil)
        await h.scheduler.memoryPressure(.normal)
        await h.advance(16)
        try #require(await foreground.waitForSynthesize(count: 2))
        #expect(foreground.synthesizedIDs == ["preview", "later"])
        try await complete(h, foreground)
        await h.finish()
    }

    @Test func queuedCloneRebindsAcrossBudgetChangeAndWorkerCrash() async throws {
        let h = try await makeHarness(models: [Self.small, Self.large, .base06B, .base17B], limitMB: 8192)
        let old = try #require(try await busyWorkers(h, ["book"]).first)
        old.delayExit.update { $0 = true }
        let request = SynthesisRequest(id: "clone", text: "试听", voice: "", language: "chinese", seed: 1,
                                       model: .base17B, referencePCM: Data(repeating: 0x3d, count: 96_000),
                                       referenceText: "参考", foreground: true)
        await h.submit(request)
        #expect(await h.scheduler.status().modelID == .base17B)
        _ = await h.configure(4096)
        #expect(await h.scheduler.status().modelID == .base06B)
        #expect(await h.scheduler.status().degradedReason != nil)
        try await complete(h, old)
        #expect(h.launcher.launched.count == 1)
        old.crash()
        for count in 2...3 {
            let worker = try #require(await h.launcher.waitForLaunches(count).last)
            #expect(await worker.waitForLoad()?.loadedModel == .base06B)
            worker.emitReady()
            try #require(await worker.waitForSynthesize(count: 1))
            #expect(worker.messages.last == .synthesize(WorkerJob(request: request)))
            if count == 2 { worker.crash() }
            else { worker.emitResult(for: "clone", model: .base06B) }
        }
        #expect(await h.result("clone")?.success?.metadata.modelID == .base06B)
        #expect(budgetViolations(h, limitMB: 8192 - MemoryBudget.playbackReserveMB).isEmpty)
        await h.finish()
    }

    @Test func auxiliaryGenerationCountsUntilRelease() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 4096)
        let stops = Observed(0)
        let token = try #require(await h.scheduler.reserveGeneration(.music, peakMB: 3600) {
            stops.update { $0 += 1 }
        })
        #expect(await h.scheduler.reserveGeneration(.soundEffect, peakMB: 300) {} == nil)
        await h.submit("play", foreground: true)
        #expect(stops.current == 1)
        await h.scheduler.memoryPressure(.critical)
        #expect(stops.current == 1)
        #expect(h.launcher.launched.isEmpty)
        await h.scheduler.releaseGeneration(token)
        await h.scheduler.releaseGeneration(token)
        #expect(await h.scheduler.reserveGeneration(.dialogue, peakMB: 100) {} == nil)
        await drain(h, ["play"])
        #expect(await h.result("play")?.success != nil)
        await h.finish()
    }

    @Test func resultRevisionFollowsTheWorkerThatSynthesizedIt() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 4096)
        let old = try #require(try await busyWorkers(h, ["old"]).first)
        try TestModels.install(Self.small, in: h.root, snapshots: [("new-snapshot", true, 10)])
        _ = await h.configure(4096)
        await h.submit("new")
        try await complete(h, old)
        #expect(await h.result("old")?.success?.metadata.modelRevision == "a")
        let fresh = try #require(await h.launcher.waitForLaunches(2).last)
        try #require(fresh !== old)
        fresh.emitReady()
        try #require(await fresh.waitForSynthesize(count: 1))
        try await complete(h, fresh)
        #expect(await h.result("new")?.success?.metadata.modelRevision == "new-snapshot")
        await h.finish()
    }

    @Test func smallPreferenceAppliesToPresetsAndQueuedAutomaticClones() async throws {
        let h = try await makeHarness(models: [Self.small, Self.large, .base06B, .base17B], limitMB: 8192)
        let json = try JSONSerialization.data(withJSONObject: [
            "modelsRoot": h.root.path, "memoryLimitMB": 8192, "preferSmall": true
        ])
        let smallConfig = try JSONDecoder().decode(ServiceConfig.self, from: json)
        #expect(await h.scheduler.configure(smallConfig).modelID == Self.small)
        let clone = SynthesisRequest(id: "clone", text: "你好", voice: "", language: "chinese", seed: 1,
                                     referencePCM: Data(repeating: 0x3d, count: 96_000), referenceText: "参考")
        await h.submit(clone)
        #expect(await h.scheduler.status().modelID == .base06B)
        let loading = try #require(h.launcher.launched.first)
        #expect(loading.messages.first?.loadedModel == .base06B)
        let automatic = await h.configure(8192)
        #expect(automatic.modelID == .base17B)
        let fresh = try #require(await h.launcher.waitForLaunches(2).last)
        #expect(await fresh.waitForLoad()?.loadedModel == .base17B)
        fresh.emitReady()
        try #require(await fresh.waitForSynthesize(count: 1))
        fresh.emitResult(for: "clone", model: .base17B)
        #expect(await h.result("clone")?.success?.metadata.modelID == .base17B)
        #expect(await h.configure(8192).modelID == Self.large)
        await h.finish()
    }

    @Test func automaticCloneFallsBackWhenLargeWeightsFailToLoad() async throws {
        let h = try await makeHarness(models: [.base06B, .base17B], limitMB: 8192)
        let clone = SynthesisRequest(id: "clone", text: "你好", voice: "", language: "chinese", seed: 1,
                                     referencePCM: Data(repeating: 0x3d, count: 96_000), referenceText: "参考")
        await h.submit(clone)
        let large = try #require(h.launcher.launched.first)
        #expect(large.messages.first?.loadedModel == .base17B)
        large.delayExit.update { $0 = true }
        large.emitLoadFailed("权重不完整")
        try #require(await large.waitForTermination())
        #expect(await h.scheduler.status().modelID == .base06B)
        #expect(h.launcher.launched.count == 1)
        large.crash()
        let fallback = try #require(await h.launcher.waitForLaunches(2).last)
        try #require(await fallback.waitForLoad()?.loadedModel == .base06B)
        fallback.emitReady()
        try #require(await fallback.waitForSynthesize(count: 1))
        fallback.emitResult(for: "clone", model: .base06B)
        #expect(await h.result("clone")?.success?.metadata.modelID == .base06B)
        await h.finish()
    }
}
