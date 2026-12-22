// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import Testing
import AWInferenceProtocol
import AWWorkerProtocol
@testable import AWInference

/// 用真实的 aw-fake-tts-worker 进程验证“卸载空闲工作进程”：空闲的结束，在忙的保留，之后的请求重新拉起。
struct UnloadIdleWorkersTests {
    private func request(_ id: String, _ text: String) -> SynthesisRequest {
        SynthesisRequest(id: id, text: text, voice: "vivian", language: "chinese", seed: 7)
    }

    private func live(_ scheduler: Scheduler) async -> [WorkerStatus] {
        await scheduler.status().workers.filter { $0.state != .stopping }
    }

    @Test func unloadsOnlyIdleWorkersAndRelaunchesLater() async throws {
        let url = try #require(ProcessWorkerHandleTests.workerURL(), "找不到 aw-fake-tts-worker，请先运行 swift build")
        let root = try TestModels.makeRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        try TestModels.install(.qwen3CustomVoice0_6B, in: root)
        // 每字 40 ms：长句约 4 秒，足够在它合成期间卸载
        var env = ProcessInfo.processInfo.environment
        env["AW_FAKE_DELAY_MS"] = "40"
        let scheduler = Scheduler(launcher: ProcessWorkerLauncher(executable: url, environment: env))
        let status = await scheduler.configure(ServiceConfig(modelsRoot: root.path, memoryLimitMB: 8192, maxLanes: 2))
        #expect(status.configured)

        let long = Task { await scheduler.submit(request("long", String(repeating: "长", count: 100))) }
        let short = await scheduler.submit(request("short", "你好"))
        guard case .success = short else { Issue.record("短句失败：\(short)"); return }
        let mixed = await eventually(timeout: .seconds(10)) { [scheduler] in
            let states = await scheduler.status().workers.map(\.state)
            return states.contains(.busy) && states.contains(.idle)
        }
        #expect(mixed)

        let unloaded = await scheduler.unloadIdleWorkers()
        #expect(unloaded == 1)
        let remaining = await live(scheduler).map(\.state)
        #expect(remaining == [.busy], "在忙的进程不应被卸载")
        let none = await scheduler.unloadIdleWorkers()
        #expect(none == 0)

        guard case .success = await long.value else { Issue.record("长句被打断"); return }
        let afterLong = await scheduler.unloadIdleWorkers()
        #expect(afterLong == 1)
        let gone = await eventually(timeout: .seconds(10)) { [scheduler] in await scheduler.status().workers.isEmpty }
        #expect(gone)
        // 卸载后再来请求，重新拉起进程
        guard case .success = await scheduler.submit(request("again", "再来")) else {
            Issue.record("卸载后请求失败"); return
        }
        let relaunched = await live(scheduler).count
        #expect(relaunched == 1)
        _ = await scheduler.unloadIdleWorkers()
    }
}
