// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import Testing
import AWInferenceProtocol
import AWWorkerProtocol
@testable import AWInference

/// 情绪指令（M2 段 C）：协议兼容 M1、校验规则、调度者把指令交给工作进程、拼成 CustomVoice 的 voice 参数。
struct InstructTests {
    private func make(instruct: String?) -> SynthesisRequest {
        SynthesisRequest(id: "r1", text: "你好", voice: "Vivian", language: "Chinese", seed: 42, instruct: instruct)
    }

    @Test func m1RequestJSONWithoutInstructDecodes() throws {
        let json = #"{"id":"r1","text":"你好","voice":"vivian","language":"chinese","seed":7}"#
        let req = try JSONDecoder().decode(SynthesisRequest.self, from: Data(json.utf8))
        #expect(req.instruct == nil)
        #expect(req.model == nil)
        let job = #"{"id":"r1","text":"你好","voice":"vivian","language":"chinese","seed":7}"#
        #expect(try JSONDecoder().decode(WorkerJob.self, from: Data(job.utf8)).instruct == nil)
    }

    @Test func instructRoundTrips() throws {
        let req = make(instruct: "用生气的语气说")
        #expect(try JSONDecoder().decode(SynthesisRequest.self, from: JSONEncoder().encode(req)) == req)
        let job = WorkerJob(id: "j", text: "t", voice: "v", language: "chinese", seed: 1, instruct: "用开心的语气说")
        #expect(try JSONDecoder().decode(WorkerJob.self, from: JSONEncoder().encode(job)) == job)
    }

    @Test func validatedTrimsAndDropsEmptyInstruct() throws {
        #expect(try make(instruct: "  用生气的语气说 \n").validated().instruct == "用生气的语气说")
        #expect(try make(instruct: "   ").validated().instruct == nil)
        #expect(try make(instruct: nil).validated().instruct == nil)
    }

    @Test func validatedRejectsTooLongInstruct() throws {
        let max = SynthesisRequest.maxInstructLength
        _ = try make(instruct: String(repeating: "气", count: max)).validated()
        do { _ = try make(instruct: String(repeating: "气", count: max + 1)).validated(); Issue.record("应抛错") }
        catch { #expect(error.kind == .invalidRequest) }
    }

    @Test func customVoicePromptJoinsSpeakerAndInstruct() {
        #expect(CustomVoicePrompt.voice(speaker: "vivian", instruct: nil) == "vivian")
        #expect(CustomVoicePrompt.voice(speaker: "vivian", instruct: "") == "vivian")
        #expect(CustomVoicePrompt.voice(speaker: "vivian", instruct: "用生气的语气说") == "vivian, 用生气的语气说")
    }

    @Test func schedulerForwardsInstructToWorker() async throws {
        let root = try TestModels.makeRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        try TestModels.install(.qwen3CustomVoice0_6B, in: root)
        let launcher = FakeLauncher()
        let scheduler = Scheduler(launcher: launcher)
        _ = await scheduler.configure(ServiceConfig(modelsRoot: root.path, memoryLimitMB: 4096, maxLanes: 1))
        let request = SynthesisRequest(id: "e1", text: "出去！", voice: "vivian", language: "chinese", seed: 7,
                                       instruct: "用非常生气、怒气冲冲的语气说")
        let task = Task { await scheduler.submit(request) }
        let worker = try #require(await launcher.waitForLaunches(1).first)
        worker.emitReady()
        #expect(await worker.waitForSynthesize(count: 1))
        let jobs = worker.messages.compactMap { if case .synthesize(let job) = $0 { job } else { nil } }
        #expect(jobs.first?.instruct == "用非常生气、怒气冲冲的语气说")
        worker.emitResult(for: "e1")
        #expect(await task.value.success != nil)
    }
}
