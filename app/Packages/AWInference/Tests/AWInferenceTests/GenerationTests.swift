// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import Testing
import AWInferenceProtocol
@testable import AWInference

extension SchedulerLifecycleTests {
    @Test func warningBlocksNewGenerationButKeepsSpeechAvailable() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 8192, pressureRecovery: .seconds(10))
        await h.scheduler.memoryPressure(.warning)
        #expect(await h.scheduler.reserveGeneration(.music, peakMB: 100) {} == nil)
        await h.submit("speech")
        await drain(h, ["speech"])
        #expect(await h.result("speech")?.success != nil)
        await h.advance(11)
        let token = try #require(await h.scheduler.reserveGeneration(.music, peakMB: 100) {})
        await h.scheduler.releaseGeneration(token)
        await h.scheduler.memoryPressure(.warning)
        await h.scheduler.memoryPressure(.normal)
        let recovered = try #require(await h.scheduler.reserveGeneration(.music, peakMB: 100) {})
        await h.scheduler.releaseGeneration(recovered)
        await h.finish()
    }

    @Test func foregroundReclaimsSecondLaneFromGeneration() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 8192)
        let busy = try #require(try await busyWorkers(h, ["book"]).first)
        let stops = Observed(0)
        let token = try #require(await h.scheduler.reserveGeneration(.music, peakMB: 4300) {
            stops.update { $0 += 1 }
        })
        await h.submit("preview", foreground: true)
        #expect(stops.current == 1)
        #expect(h.launcher.launched.count == 1)
        await h.scheduler.releaseGeneration(token)
        let preview = try #require(h.launcher.launched.last)
        try #require(preview !== busy)
        preview.emitReady()
        try #require(await preview.waitForSynthesize(count: 1))
        try await complete(h, preview)
        try await complete(h, busy)
        await h.finish()
    }

    @Test func warningStopsOptionalGenerationOnce() async throws {
        let h = try await makeHarness(models: [Self.large], limitMB: 16384)
        let stops = Observed(0)
        let token = try #require(await h.scheduler.reserveGeneration(.soundEffect, peakMB: 9600) {
            stops.update { $0 += 1 }
        })
        await h.scheduler.memoryPressure(.warning)
        #expect(stops.current == 1)
        await h.scheduler.memoryPressure(.critical)
        #expect(stops.current == 1)
        #expect(await h.scheduler.reservations.count == 1)
        await h.scheduler.releaseGeneration(token)
        #expect(await h.scheduler.reservations.isEmpty)
        await h.finish()
    }
}

struct GenerationTests {
    @Test func soundEffectRequiresPhysicalMemoryAndPlaybackHeadroom() {
        let gib: UInt64 = 1_073_741_824
        let needed = MemoryBudget.generationPeakMB(.soundEffect) + MemoryBudget.playbackReserveMB
        #expect(MemoryBudget.generationBlockReason(.soundEffect, limitMB: needed,
                                                    physicalMemoryBytes: 8 * gib) != nil)
        #expect(MemoryBudget.generationBlockReason(.soundEffect, limitMB: needed - 1,
                                                    physicalMemoryBytes: 16 * gib) != nil)
        #expect(MemoryBudget.generationBlockReason(.soundEffect, limitMB: needed,
                                                    physicalMemoryBytes: 16 * gib) == nil)
    }

    @Test func processFailuresReleaseReservationsAndAllowRetry() async throws {
        let root = try TestModels.makeRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        let fm = FileManager.default
        let snapshot = root.appendingPathComponent("hub/models--Serveurperso--ACE-Step-1.5-GGUF/snapshots/test")
        try fm.createDirectory(at: snapshot, withIntermediateDirectories: true)
        for file in [GenerationProcess.lm, GenerationProcess.dit, "Qwen3-Embedding-0.6B-Q8_0.gguf", "vae-BF16.gguf"] {
            try Data().write(to: snapshot.appendingPathComponent(file))
        }
        func install(_ tool: String, body: String) throws {
            let url = root.appendingPathComponent(tool)
            try Data("#!/bin/sh\n\(body)\n".utf8).write(to: url)
            try fm.setAttributes([.posixPermissions: 0o700], ofItemAtPath: url.path)
        }
        let scheduler = Scheduler(launcher: FakeLauncher())
        _ = await scheduler.configure(ServiceConfig(modelsRoot: root.path, memoryLimitMB: 8192))
        let request = GenerationRequest(mode: .music, prompt: "钢琴", seconds: 10, seed: 42)
        try install("ace-synth", body: "exit 0")
        for (body, expected) in [("exec /bin/sleep 30", InferenceError.Kind.timedOut),
                                 ("exit 7", .workerCrashed), ("exit 0", .synthesisFailed)] {
            try install("ace-lm", body: body)
            let tools = GenerationTools(directory: root, timeout: expected == .timedOut ? .milliseconds(100) : .seconds(5))
            do {
                _ = try await scheduler.generate(request, tools: tools)
                Issue.record("没有有效的输出文件，应报告错误")
            } catch { #expect(error.kind == expected) }
            #expect(await scheduler.reservations.isEmpty)
            #expect(await scheduler.generationTasks.isEmpty)
        }
    }

    @Test func validateBeforeLaunching() throws {
        for mode in GenerationMode.allCases {
            for prompt in ["", "  ", "a\u{0}b", String(repeating: "雨", count: 501)] {
                #expect(throws: InferenceError.self) {
                    try GenerationRequest(mode: mode, prompt: prompt, seconds: 10, seed: 0).validate()
                }
            }
            for seconds in [0, mode.seconds.upperBound + 1] {
                #expect(throws: InferenceError.self) {
                    try GenerationRequest(mode: mode, prompt: "雨", seconds: seconds, seed: 1).validate()
                }
            }
            let request = GenerationRequest(mode: mode, prompt: " 雨 ", seconds: 10, seed: .max)
            try request.validate()
            #expect(request.prompt == "雨")
            #expect(try JSONDecoder().decode(GenerationRequest.self, from: JSONEncoder().encode(request)) == request)
        }
    }

    @Test func smallTierAndEarlyCancelNeverLaunch() async throws {
        let scheduler = Scheduler(launcher: FakeLauncher())
        let root = try TestModels.makeRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        _ = await scheduler.configure(ServiceConfig(modelsRoot: root.path, memoryLimitMB: 4096))
        for mode in GenerationMode.allCases {
            let request = GenerationRequest(mode: mode, prompt: "雨", seconds: 10, seed: 9)
            let tools = GenerationTools(directory: root)
            do {
                _ = try await scheduler.generate(request, tools: tools)
                Issue.record("小内存档不应启动重型进程")
            } catch { #expect(error.kind == .serviceUnavailable) }
            await scheduler.cancel(id: request.id.uuidString)
            do {
                _ = try await scheduler.generate(request, tools: tools)
                Issue.record("取消先于生成时应终止")
            } catch { #expect(error.kind == .cancelled) }
            #expect(await scheduler.reservations.isEmpty)
        }
    }

    /// 仅显式指定本机工具和快照缓存时运行。使用固定的合成描述，不读取工程或书稿。
    @Test(.enabled(if: ProcessInfo.processInfo.environment["AW_GENERATION_TEST_BIN"] != nil))
    func localGeneration() async throws {
        let env = ProcessInfo.processInfo.environment
        let tools = GenerationTools(directory: URL(fileURLWithPath: try #require(env["AW_GENERATION_TEST_BIN"])))
        let root = try #require(env["AW_GENERATION_TEST_MODELS"])
        let scheduler = Scheduler(launcher: FakeLauncher())
        _ = await scheduler.configure(ServiceConfig(modelsRoot: root, memoryLimitMB: 16_384))
        for mode in GenerationMode.allCases {
            let music = mode == .music
            let request = GenerationRequest(mode: mode, prompt: music
                ? "Quiet instrumental chamber music, soft piano, warm strings, slow tempo, no vocals"
                : "Three gentle knocks on a wooden door, dry sound, quiet room",
                seconds: music ? 60 : 5, seed: 42)
            let first = Task { try await scheduler.generate(request, tools: tools) }
            try #require(await eventually { await scheduler.reservations.count == 1 })
            try await Task.sleep(for: .milliseconds(750))
            let stop = ContinuousClock.now
            await scheduler.memoryPressure(.critical)
            let cancelled = await first.result
            #expect((cancelled.failure as? InferenceError)?.kind == .cancelled)
            #expect(await scheduler.reservations.isEmpty)
            print("M6-07 \(mode) 抢占至退出 \(ContinuousClock.now - stop)")
            await scheduler.memoryPressure(.normal)
            let output = try await scheduler.generate(request, tools: tools)
            let meta = output.metadata
            print("M6-07 \(meta.modelVersion) 音频 \(meta.audioSeconds)s 总耗时 \(meta.wallSeconds)s 峰值 \(meta.peakMB)MB")
            #expect(meta.peakMB > 0)
            #expect(meta.parameters.contains(#""seed":42"#))
            #expect(output.wav.starts(with: Data("RIFF".utf8)))
            #expect(await scheduler.reservations.isEmpty)
            if let path = env["AW_GENERATION_TEST_OUT"] {
                let url = URL(fileURLWithPath: path).appendingPathComponent(mode.rawValue + ".wav")
                try output.wav.write(to: url, options: .withoutOverwriting)
            }
        }
    }
}
