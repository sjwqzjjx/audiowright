// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import Testing
import AWInferenceProtocol
@testable import AWWorkerProtocol

struct FrameTests {
    private func u32be(_ v: UInt32) -> Data {
        Data([UInt8(v >> 24 & 0xff), UInt8(v >> 16 & 0xff), UInt8(v >> 8 & 0xff), UInt8(v & 0xff)])
    }

    private func decodeOne(_ data: Data) throws -> Frame {
        var decoder = FrameDecoder()
        let frames = try decoder.append(data)
        try #require(frames.count == 1)
        return frames[0]
    }

    @Test func roundTripEachMessage() throws {
        let job = WorkerJob(id: "j1", text: "你好", voice: "vivian", language: "chinese", seed: 7)
        let scheduler: [SchedulerToWorker] = [
            .load(modelDir: "/tmp/m", modelID: .qwen3CustomVoice0_6B),
            .transcribe(id: "r", path: "/tmp/音频.wav", language: "zh"),
            .synthesize(job), .cancel(id: "j1"), .shutdown,
        ]
        for message in scheduler {
            let frame = try decodeOne(try FrameCodec.encode(message))
            #expect(try FrameCodec.decode(SchedulerToWorker.self, from: frame) == message)
            #expect(frame.payload.isEmpty)
        }

        let pcm = Data(repeating: 0x3c, count: 24_000 * 4)   // 1 秒 Float32 @24 kHz
        let meta = SynthesisMetadata(sampleRate: 24_000, modelID: .qwen3CustomVoice1_7B,
                                     audioSeconds: 1, generationSeconds: 0.5, workerPeakMemoryMB: 3000)
        let worker: [(WorkerToScheduler, Data)] = [
            (.ready(voices: ["vivian"], languages: ["chinese"], sampleRate: 24_000), Data()),
            (.loadFailed(message: "坏了"), Data()),
            (.firstAudio(id: "j1"), Data()),
            (.transcript(id: "r", text: "今天的风有点大"), Data()),
            (.result(id: "j1", metadata: meta), pcm),
            (.failed(id: "j1", error: InferenceError(.synthesisFailed, "x")), Data()),
        ]
        for (message, payload) in worker {
            let frame = try decodeOne(try FrameCodec.encode(message, payload: payload))
            #expect(try FrameCodec.decode(WorkerToScheduler.self, from: frame) == message)
            #expect(frame.payload == payload)
        }
    }

    @Test func splitAcrossChunks() throws {
        let bytes = try FrameCodec.encode(SchedulerToWorker.cancel(id: "a"), payload: Data([1, 2, 3]))
        var decoder = FrameDecoder()
        var produced: [Frame] = []
        for (i, byte) in bytes.enumerated() {
            let out = try decoder.append(Data([byte]))
            if i < bytes.count - 1 { #expect(out.isEmpty) }
            produced += out
        }
        #expect(produced.count == 1)
        #expect(produced[0].payload == Data([1, 2, 3]))
        #expect(!decoder.hasPartialFrame)
    }

    @Test func coalescedFrames() throws {
        let ids = ["a", "b", "c"]
        var bytes = Data()
        for id in ids { bytes.append(try FrameCodec.encode(SchedulerToWorker.cancel(id: id))) }
        var decoder = FrameDecoder()
        let frames = try decoder.append(bytes)
        #expect(frames.count == 3)
        let decoded = try frames.map { try FrameCodec.decode(SchedulerToWorker.self, from: $0) }
        #expect(decoded == ids.map { .cancel(id: $0) })
    }

    @Test func rejectsOversizedHeader() {
        var decoder = FrameDecoder()
        #expect(throws: FrameError.headerTooLarge(FrameCodec.maxHeaderBytes + 1)) {
            try decoder.append(u32be(UInt32(FrameCodec.maxHeaderBytes + 1)))
        }
    }

    @Test func rejectsOversizedPayload() {
        var decoder = FrameDecoder()
        var bytes = u32be(2)
        bytes.append(Data("{}".utf8))
        bytes.append(u32be(UInt32(FrameCodec.maxPayloadBytes + 1)))
        #expect(throws: FrameError.payloadTooLarge(FrameCodec.maxPayloadBytes + 1)) {
            try decoder.append(bytes)
        }
    }

    @Test func truncatedFrameIsReported() throws {
        let bytes = try FrameCodec.encode(SchedulerToWorker.cancel(id: "a"), payload: Data(repeating: 9, count: 10))
        var decoder = FrameDecoder()
        #expect(!decoder.hasPartialFrame)
        let frames = try decoder.append(bytes.prefix(bytes.count / 2))
        #expect(frames.isEmpty)
        #expect(decoder.hasPartialFrame)
    }

    @Test func unknownMessageIsMalformed() {
        let frame = Frame(header: Data(#"{"bogus":{}}"#.utf8), payload: Data())
        do {
            _ = try FrameCodec.decode(SchedulerToWorker.self, from: frame)
            Issue.record("应当抛错")
        } catch {
            guard case .malformedHeader = error else {
                Issue.record("错误类型不对：\(error)")
                return
            }
        }
    }

    @Test func encodingNaNMetadataThrows() {
        let meta = SynthesisMetadata(sampleRate: 24_000, modelID: .qwen3CustomVoice0_6B,
                                     audioSeconds: .nan, generationSeconds: 1, workerPeakMemoryMB: 1)
        do {
            _ = try FrameCodec.encode(WorkerToScheduler.result(id: "j", metadata: meta))
            Issue.record("应当抛错")
        } catch {
            guard case .encodingFailed = error else {
                Issue.record("错误类型不对：\(error)")
                return
            }
        }
    }

    @Test func encodeRejectsOversizedPayload() {
        let big = Data(count: FrameCodec.maxPayloadBytes + 1)
        #expect(throws: FrameError.payloadTooLarge(FrameCodec.maxPayloadBytes + 1)) {
            try FrameCodec.encode(SchedulerToWorker.shutdown, payload: big)
        }
    }
}
