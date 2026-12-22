// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import Testing
import AWInferenceProtocol
import AWWorkerProtocol
@testable import AWInference

struct WorkerLoopTests {
    static let configJSON = #"{"talker_config":{"spk_id":{"vivian":1,"Ryan":2},"codec_language_id":{"chinese":1,"english":2}}}"#

    struct Harness {
        let pipe = MessagePipe()
        let out = OutputCollector()
        let modelDir: URL
        let loader: SynthesizerLoader
        let task: Task<Int32, Never>

        init(loader: @escaping SynthesizerLoader = { _, _ in FakeSynthesizer() }) throws {
            let dir = FileManager.default.temporaryDirectory.appendingPathComponent("aw-wl-\(UUID().uuidString)")
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            try Data(WorkerLoopTests.configJSON.utf8).write(to: dir.appendingPathComponent("config.json"))
            modelDir = dir
            self.loader = loader
            let loop = WorkerLoop(input: pipe.stream, output: out.sink, loader: loader, peakMemoryMB: { 1234 })
            task = Task { await loop.run() }
        }

        func load() throws {
            try pipe.send(.load(modelDir: modelDir.path, modelID: .qwen3CustomVoice0_6B))
        }

        func job(_ id: String, _ text: String) -> SchedulerToWorker {
            .synthesize(WorkerJob(id: id, text: text, voice: "vivian", language: "chinese", seed: 1))
        }

        func cleanup() { try? FileManager.default.removeItem(at: modelDir) }
    }

    @Test func loadThenReady() async throws {
        let h = try Harness(); defer { h.cleanup() }
        try h.load()
        let (msg, _) = try #require(await h.out.wait { if case .ready = $0 { true } else { false } })
        #expect(msg == .ready(voices: ["ryan", "vivian"], languages: ["chinese", "english"], sampleRate: 24000))
        try h.pipe.send(.shutdown)
        #expect(await h.task.value == 0)
    }

    @Test func loadFailureReported() async throws {
        struct Boom: Error {}
        let h = try Harness(loader: { _, _ in throw Boom() }); defer { h.cleanup() }
        try h.load()
        _ = try #require(await h.out.wait { if case .loadFailed = $0 { true } else { false } })
        #expect(await h.task.value == 1)
    }

    @Test func firstMessageMustBeLoad() async throws {
        let h = try Harness(); defer { h.cleanup() }
        try h.pipe.send(h.job("a", "你好"))
        _ = try #require(await h.out.wait { if case .loadFailed = $0 { true } else { false } })
        #expect(await h.task.value == 2)
    }

    @Test func synthesizeReturnsPCM() async throws {
        let h = try Harness(); defer { h.cleanup() }
        try h.load()
        try h.pipe.send(h.job("a", "你好"))
        let (msg, frame) = try #require(await h.out.wait { if case .result = $0 { true } else { false } })
        guard case .result(let id, let meta) = msg else { Issue.record("不是 result"); return }
        #expect(id == "a")
        #expect(frame.payload.count == 2 * 240 * 4)
        #expect(meta.sampleRate == 24000)
        #expect(meta.modelID == .qwen3CustomVoice0_6B)
        #expect(meta.workerPeakMemoryMB == 1234)
        #expect(abs(meta.audioSeconds - 480.0 / 24000.0) < 1e-9)
        #expect(meta.generationSeconds >= 0)
        let first = frame.payload.withUnsafeBytes { Float(bitPattern: UInt32(littleEndian: $0.loadUnaligned(as: UInt32.self))) }
        #expect(first == 0.25)
        h.pipe.finish()
        #expect(await h.task.value == 0)
    }

    @Test func cancelDuringSynthesis() async throws {
        let h = try Harness(); defer { h.cleanup() }
        try h.load()
        try h.pipe.send(h.job("a", "SLOW"))
        try await Task.sleep(for: .milliseconds(20))
        try h.pipe.send(.cancel(id: "a"))
        let (msg, _) = try #require(await h.out.wait(timeout: .milliseconds(200)) { if case .failed = $0 { true } else { false } })
        #expect(msg == .failed(id: "a", error: InferenceError(.cancelled, "已取消")))
        // 取消后不应再有 result，通道可复用。
        try h.pipe.send(h.job("b", "好"))
        _ = try #require(await h.out.wait { if case .result(let id, _) = $0 { id == "b" } else { false } })
        #expect(!h.out.messages.contains { if case .result(let id, _) = $0 { id == "a" } else { false } })
        h.pipe.finish()
        _ = await h.task.value
    }

    @Test func cancellationWaitsForUncooperativeSynthesizer() async throws {
        struct SlowExit: SpeechSynthesizer {
            let sampleRate = 24000
            let active = Observed(0)
            let peak = Observed(0)
            let started = Observed(false)
            let release = Observed(false)

            func synthesize(_ job: WorkerJob, firstAudio: @escaping FirstAudio) async throws -> [Float] {
                active.update { $0 += 1 }
                defer { active.update { $0 -= 1 } }
                peak.update { $0 = max($0, active.current) }
                await firstAudio()
                await firstAudio()
                if job.id == "a" {
                    started.update { $0 = true }
                    // 即使收到取消，仍要等测试允许退出才返回成功。
                    _ = await release.wait { $0 }
                }
                return [0.25]
            }
        }
        let synth = SlowExit()
        let h = try Harness(loader: { _, _ in synth })
        defer { h.cleanup() }
        try h.load()
        try h.pipe.send(h.job("a", "第一句"))
        try #require(await synth.started.wait { $0 })
        try h.pipe.send(.cancel(id: "a"))
        try h.pipe.send(.cancel(id: "a"))
        try h.pipe.send(h.job("b", "抢占"))
        _ = try #require(await h.out.wait {
            if case .failed("b", let error) = $0 { error.kind == .invalidRequest } else { false }
        })
        #expect(!h.out.messages.contains { if case .failed("a", _) = $0 { true } else { false } })
        synth.release.update { $0 = true }
        _ = try #require(await h.out.wait {
            if case .failed("a", let error) = $0 { error.kind == .cancelled } else { false }
        })
        try h.pipe.send(h.job("c", "下一句"))
        _ = try #require(await h.out.wait { if case .result("c", _) = $0 { true } else { false } })
        h.pipe.finish()
        #expect(await h.task.value == 0)
        #expect(synth.peak.current == 1)
        #expect(h.out.messages.filter { $0 == .firstAudio(id: "a") }.count == 1)
        #expect(h.out.messages.filter { if case .failed("a", _) = $0 { true } else { false } }.count == 1)
        #expect(!h.out.messages.contains { if case .result("a", _) = $0 { true } else { false } })
    }

    @Test func failingSynthesisReported() async throws {
        let h = try Harness(); defer { h.cleanup() }
        try h.load()
        try h.pipe.send(h.job("a", "FAIL"))
        let (msg, _) = try #require(await h.out.wait { if case .failed = $0 { true } else { false } })
        guard case .failed(let id, let error) = msg else { return }
        #expect(id == "a")
        #expect(error.kind == .synthesisFailed)
        #expect(error.message.contains("假合成器"))
        h.pipe.finish()
        #expect(await h.task.value == 0)
    }

    @Test func secondSynthesizeWhileBusyRejected() async throws {
        let h = try Harness(); defer { h.cleanup() }
        try h.load()
        try h.pipe.send(h.job("a", "SLOW"))
        try h.pipe.send(h.job("b", "好"))
        let (msg, _) = try #require(await h.out.wait { if case .failed(let id, _) = $0 { id == "b" } else { false } })
        guard case .failed(_, let error) = msg else { return }
        #expect(error.kind == .invalidRequest)
        h.pipe.finish()
        #expect(await h.task.value == 0)
    }

    @Test func unencodableResultBecomesFailure() async throws {
        struct NaNSynth: SpeechSynthesizer {
            var sampleRate: Int { 0 }  // audioSeconds = inf/NaN，JSON 编码会失败
            func synthesize(_ job: WorkerJob, firstAudio: @escaping FirstAudio) async throws -> [Float] { [] }
        }
        let h = try Harness(loader: { _, _ in NaNSynth() }); defer { h.cleanup() }
        try h.load()
        try h.pipe.send(h.job("a", "好"))
        let (msg, _) = try #require(await h.out.wait { if case .failed = $0 { true } else { false } })
        guard case .failed(_, let error) = msg else { return }
        #expect(error.kind == .synthesisFailed)
        h.pipe.finish()
        #expect(await h.task.value == 0)
    }

    @Test func eofExitsCleanly() async throws {
        let h = try Harness(); defer { h.cleanup() }
        try h.load()
        try h.pipe.send(h.job("a", "SLOW"))
        try await Task.sleep(for: .milliseconds(20))
        h.pipe.finish()
        #expect(await h.task.value == 0)
        #expect(!h.out.messages.contains { if case .failed = $0 { true } else { false } })
    }

    @Test func truncatedInputExitsWithError() async throws {
        let h = try Harness(); defer { h.cleanup() }
        try h.load()
        let full = try FrameCodec.encode(SchedulerToWorker.shutdown)
        h.pipe.sendRaw(full.prefix(full.count - 1))
        h.pipe.finish()
        #expect(await h.task.value == 3)
    }

    @Test func malformedHeaderExitsWithError() async throws {
        let h = try Harness(); defer { h.cleanup() }
        h.pipe.sendRaw(FrameCodec.encode(Frame(header: Data("not json".utf8), payload: Data())))
        #expect(await h.task.value == 3)
    }
}
