// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import Testing
import AWInferenceProtocol
import AWWorkerProtocol
@testable import AWInference

struct LlmWorkerLoopTests {
    struct Harness {
        let pipe = MessagePipe()
        let out = OutputCollector()
        let task: Task<Int32, Never>

        init(tts: SynthesizerLoader? = nil,
             llm: LlmLoader? = { _, _ in FakeJsonGenerator() }) {
            let loop = WorkerLoop(input: pipe.stream, output: out.sink, loader: tts, llmLoader: llm,
                                  peakMemoryMB: { 2222 })
            task = Task { await loop.run() }
        }

        func loadLlm(_ id: LlmModelID = .qwen3_1_7B) throws {
            try pipe.send(.loadLlm(modelDir: "/tmp/does-not-matter", modelID: id))
        }

        func complete(_ id: String, _ user: String) throws {
            try pipe.send(.complete(LlmJob(id: id, system: "系统", user: user, schemaJSON: #"{"type":"object"}"#,
                                           maxTokens: 100, temperature: 0.3, seed: 1)))
        }

        func waitReady() async -> Bool {
            await out.wait { if case .ready = $0 { true } else { false } } != nil
        }

        func failure(_ id: String) async -> InferenceError? {
            guard let (msg, _) = await out.wait(where: { if case .failed(id, _) = $0 { true } else { false } }),
                  case .failed(_, let error) = msg else { return nil }
            return error
        }
    }

    @Test func llmLoadThenComplete() async throws {
        let h = Harness()
        try h.loadLlm()
        let (ready, _) = try #require(await h.out.wait { if case .ready = $0 { true } else { false } })
        #expect(ready == .ready(voices: [], languages: [], sampleRate: 0))
        try h.complete("a", "你好")
        let (msg, frame) = try #require(await h.out.wait { if case .completed = $0 { true } else { false } })
        guard case .completed(let id, let meta) = msg else { Issue.record("不是 completed"); return }
        #expect(id == "a")
        #expect(meta.modelID == .qwen3_1_7B)
        #expect(meta.promptTokens == 7)
        #expect(meta.outputTokens == 3)
        #expect(meta.workerPeakMemoryMB == 2222)
        #expect(String(decoding: frame.payload, as: UTF8.self) == #"{"echo":6}"#)
        try h.pipe.send(.shutdown)
        #expect(await h.task.value == 0)
    }

    @Test func llmGeneratorFailureIsReported() async throws {
        let h = Harness()
        try h.loadLlm()
        #expect(await h.waitReady())
        try h.complete("b", "FAIL")
        let error = try #require(await h.failure("b"))
        #expect(error.kind == .generationFailed)
        #expect(error.message.contains("假生成器按要求失败"))
    }

    @Test func truncatedGenerationIsReportedAsFailure() async throws {
        let h = Harness()
        try h.loadLlm()
        #expect(await h.waitReady())
        try h.complete("c", "TRUNC")
        let error = try #require(await h.failure("c"))
        #expect(error.kind == .generationFailed)
        #expect(error.message == "输出达到 maxTokens 仍未结束")
        // 失败后还能接着用
        try h.complete("d", "好")
        #expect(await h.out.wait { if case .completed("d", _) = $0 { true } else { false } } != nil)
    }

    @Test func llmCancelStopsGeneration() async throws {
        let h = Harness()
        try h.loadLlm()
        #expect(await h.waitReady())
        try h.complete("e", "SLOW")
        try await Task.sleep(for: .milliseconds(50))
        try h.pipe.send(.cancel(id: "e"))
        #expect(await h.failure("e")?.kind == .cancelled)
        try await Task.sleep(for: .milliseconds(100))
        #expect(!h.out.messages.contains { if case .completed("e", _) = $0 { true } else { false } })
    }

    /// 生成器没停下之前不能回“已取消”：否则调度者以为进程空闲，cancelGrace 超时杀进程的兜底永远不触发。
    @Test func llmCancelRepliesOnlyAfterGenerationStops() async throws {
        let h = Harness()
        try h.loadLlm()
        #expect(await h.waitReady())
        let clock = ContinuousClock()
        let start = clock.now
        try h.complete("f", "STUBBORN")
        try await Task.sleep(for: .milliseconds(50))
        try h.pipe.send(.cancel(id: "f"))
        let error = await h.failure("f")
        #expect(error?.kind == .cancelled)
        #expect(clock.now - start >= .milliseconds(380), "生成停下之前就回了已取消")
        try await Task.sleep(for: .milliseconds(50))
        #expect(!h.out.messages.contains { if case .completed("f", _) = $0 { true } else { false } })
        // 回复之后马上能接下一个请求
        try h.complete("g", "好")
        #expect(await h.out.wait { if case .completed("g", _) = $0 { true } else { false } } != nil)
    }

    @Test func llmLoadFailureReported() async throws {
        struct Boom: Error {}
        let h = Harness(llm: { _, _ in throw Boom() })
        try h.loadLlm()
        #expect(await h.out.wait { if case .loadFailed = $0 { true } else { false } } != nil)
        #expect(await h.task.value == 1)
    }

    @Test func ttsWorkerRejectsLoadLlm() async throws {
        let h = Harness(tts: { _, _ in FakeSynthesizer() }, llm: nil)
        try h.loadLlm()
        let (msg, _) = try #require(await h.out.wait { if case .loadFailed = $0 { true } else { false } })
        #expect(msg == .loadFailed(message: "此工作进程不支持 LLM"))
        #expect(await h.task.value == 2)
    }

    @Test func llmWorkerRejectsLoad() async throws {
        let h = Harness()
        try h.pipe.send(.load(modelDir: "/tmp/x", modelID: .qwen3CustomVoice0_6B))
        let (msg, _) = try #require(await h.out.wait { if case .loadFailed = $0 { true } else { false } })
        #expect(msg == .loadFailed(message: "此工作进程不支持 TTS"))
        #expect(await h.task.value == 2)
    }

    @Test func llmWorkerRejectsSynthesize() async throws {
        let h = Harness()
        try h.loadLlm()
        #expect(await h.waitReady())
        try h.pipe.send(.synthesize(WorkerJob(id: "s", text: "你好", voice: "vivian", language: "chinese", seed: 1)))
        #expect(await h.failure("s")?.kind == .invalidRequest)
    }
}
