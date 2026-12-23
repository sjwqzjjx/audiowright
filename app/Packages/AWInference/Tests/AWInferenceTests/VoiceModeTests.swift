// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import Testing
import AWInferenceProtocol
import AWWorkerProtocol
@testable import AWInference

struct VoiceModeTests {
    @Test func metadataPreservesRevisionAndAcceptsOldWorkerJSON() throws {
        let original = SynthesisMetadata(sampleRate: 24_000, modelID: .base17B, audioSeconds: 1,
                                         generationSeconds: 0.4, workerPeakMemoryMB: 4000)
        let legacy = try JSONEncoder().encode(original)
        var json = try #require(JSONSerialization.jsonObject(with: legacy) as? [String: Any])
        json["modelRevision"] = "snapshot-a"
        let data = try JSONSerialization.data(withJSONObject: json)
        let decoded = try JSONDecoder().decode(SynthesisMetadata.self, from: data)
        #expect(decoded.modelRevision == "snapshot-a")
        #expect(original.modelRevision == nil)
        #expect(try JSONDecoder().decode(SynthesisMetadata.self, from: JSONEncoder().encode(decoded)) == decoded)
        #expect(try JSONDecoder().decode(SynthesisMetadata.self, from: legacy) == original)
    }

    @Test func cloneRequestSurvivesServiceJSON() throws {
        let json = """
        {"id":"r","text":"测试","voice":"","language":"chinese","seed":3,
         "model":"qwen3-tts-0.6b-base-8bit","referencePCM":"AAAAPw==","referenceText":"参考","foreground":true}
        """
        let request = try JSONDecoder().decode(SynthesisRequest.self, from: Data(json.utf8))
        let data = try JSONEncoder().encode(request)
        let result = try #require(JSONSerialization.jsonObject(with: data) as? [String: Any])
        #expect(result["referencePCM"] as? String == "AAAAPw==")
        #expect(result["referenceText"] as? String == "参考")
        #expect(result["foreground"] as? Bool == true)
    }

    @Test func nonPresetConfigNeedsNoSpeakerTable() throws {
        let root = try TestModels.makeRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        for type in ["base", "voice_design"] {
            let config = """
            {"tts_model_type":"\(type)","talker_config":{"codec_language_id":{"Chinese":1}}}
            """
            try Data(config.utf8).write(to: root.appendingPathComponent("config.json"))
            let parsed = try ModelConfig.read(directory: root)
            #expect(parsed.voices.isEmpty)
            #expect(parsed.languages == ["chinese"])
        }
    }

    private func clone(_ model: ModelID? = .base06B) -> SynthesisRequest {
        SynthesisRequest(id: "r", text: "目标", voice: "", language: "Chinese", seed: 7, model: model,
                         referencePCM: Data(repeating: 0x3c, count: 96_000), referenceText: "  参考 \n", foreground: true)
    }

    @Test func legacyRequestUsesBackgroundCustomVoice() throws {
        let json = #"{"id":"r","text":"目标","voice":"Vivian","language":"Chinese","seed":7}"#
        let request = try JSONDecoder().decode(SynthesisRequest.self, from: Data(json.utf8)).validated()
        #expect(!request.foreground)
        #expect(request.model == nil)
        #expect(request.voice == "vivian")
        #expect(request.referencePCM == nil && request.referenceText == nil && request.designPrompt == nil)
    }

    @Test func validatesCloneAndDesignForExplicitOrAutomaticSelection() throws {
        for model in [nil, ModelID.base06B, .base17B] {
            let request = try clone(model).validated()
            #expect(request.referenceText == "参考" && request.foreground)
            #expect(request.voice.isEmpty && request.language == "chinese")
            #expect(request.model == model)
        }
        for model in [nil, ModelID.voiceDesign17B] {
            var request = SynthesisRequest(id: "d", text: "你好", voice: "", language: "Chinese", seed: 9,
                                           model: model, designPrompt: " Low, Calm 旁白\n")
            let job = WorkerJob(request: try request.validated())
            #expect(job.designPrompt == "Low, Calm 旁白")
            #expect(job.voice.isEmpty && job.referencePCM == nil)
            request.designPrompt = " \n"
            #expect(throws: InferenceError.self) { try request.validated() }
        }
    }

    @Test func rejectsAmbiguousOrIncompleteRequests() {
        var request = clone()
        request.referenceText = " "
        #expect(throws: InferenceError.self) { try request.validated() }
        request = clone(nil)
        request.referencePCM = nil
        #expect(throws: InferenceError.self) { try request.validated() }
        request = clone(nil)
        request.designPrompt = "温暖"
        #expect(throws: InferenceError.self) { try request.validated() }
        request = clone(.qwen3CustomVoice0_6B)
        #expect(throws: InferenceError.self) { try request.validated() }
        request = clone(.voiceDesign17B)
        request.designPrompt = "男声"
        #expect(throws: InferenceError.self) { try request.validated() }
        request = clone()
        request.instruct = "生气"
        #expect(throws: InferenceError.self) { try request.validated() }
    }

    @Test func promptAndTranscriptHaveBoundedLength() throws {
        let limit = String(repeating: "字", count: SynthesisRequest.maxTextLength)
        var request = clone()
        request.referenceText = limit
        _ = try request.validated()
        request.referenceText = limit + "字"
        #expect(throws: InferenceError.self) { try request.validated() }
        var design = SynthesisRequest(id: "d", text: "你好", voice: "", language: "chinese", seed: 7,
                                      model: .voiceDesign17B, designPrompt: limit)
        let message = SchedulerToWorker.synthesize(WorkerJob(request: try design.validated()))
        var decoder = FrameDecoder()
        let frame = try #require(try decoder.append(FrameCodec.encode(message)).first)
        #expect(frame.payload.isEmpty)
        #expect(try FrameCodec.decode(SchedulerToWorker.self, from: frame) == message)
        design.designPrompt = limit + "字"
        #expect(throws: InferenceError.self) { try design.validated() }
    }

    @Test func rejectsUnsafePCM() {
        var request = clone()
        for data in [Data(), Data(count: 4), Data(count: 96_001),
                     Data(count: SynthesisRequest.maxReferenceBytes + 4), Data(repeating: 0xff, count: 96_000)] {
            request.referencePCM = data
            #expect(throws: InferenceError.self) { try request.validated() }
        }
    }

    @Test func thirtySecondsTravelInBinaryPayload() throws {
        var request = clone(.base17B)
        request.referencePCM = Data(repeating: 0x3c, count: 30 * 24_000 * 4)
        let job = WorkerJob(request: try request.validated())
        let message = SchedulerToWorker.synthesize(job)
        let bytes = try FrameCodec.encode(message)
        var decoder = FrameDecoder()
        #expect(try decoder.append(bytes.prefix(1024)).isEmpty)
        let frame = try #require(try decoder.append(bytes.dropFirst(1024)).first)
        #expect(frame.header.count < 1024)
        #expect(frame.payload == request.referencePCM)
        #expect(try FrameCodec.decode(SchedulerToWorker.self, from: frame) == message)
        let duplicate = Frame(header: try JSONEncoder().encode(message), payload: Data([1]))
        #expect(throws: FrameError.self) { try FrameCodec.decode(SchedulerToWorker.self, from: duplicate) }
    }

    @Test func catalogChecksModelFamilyAndSize() throws {
        let root = try TestModels.makeRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        let catalog = ModelCatalog(root: root)
        let repo = try TestModels.install(.base17B, in: root)
        let url = repo.appendingPathComponent("snapshots/a/config.json")
        for (family, size) in [("base", "0b6"), ("voice_design", "1b7"), ("base", "1b7")] {
            let json = """
            {"tts_model_type":"\(family)","tts_model_size":"\(size)","talker_config":{"codec_language_id":{"english":1}}}
            """
            try Data(json.utf8).write(to: url)
            #expect((catalog.find(.base17B) != nil) == (size == "1b7" && family == "base"))
        }
        #expect(catalog.find(.base17B)?.config.voices == [])
        #expect(throws: InferenceError.self) { try catalog.resolve(limitMB: 8192, requested: .voiceDesign17B) }
    }

    @Test func workerChecksLoadedModelBeforeSendingPCMToSynthesizer() async throws {
        struct Recorder: SpeechSynthesizer {
            let sampleRate = 24_000
            let received = Observed<[WorkerJob]>([])
            func synthesize(_ job: WorkerJob, firstAudio: @escaping FirstAudio) async throws -> [Float] {
                received.update { $0.append(job) }
                await firstAudio()
                return [0.3]
            }
        }
        let recorder = Recorder()
        let h = try WorkerLoopTests.Harness(loader: { _, _ in recorder })
        defer { h.pipe.finish(); h.cleanup() }
        let config = #"{"tts_model_type":"base","talker_config":{"codec_language_id":{"Chinese":1}}}"#
        try Data(config.utf8).write(to: h.modelDir.appendingPathComponent("config.json"))
        try h.pipe.send(.load(modelDir: h.modelDir.path, modelID: .base06B))
        _ = try #require(await h.out.wait { $0 == .ready(voices: [], languages: ["chinese"], sampleRate: 24_000) })
        try h.pipe.send(h.job("bad", "没有参考音频"))
        _ = try #require(await h.out.wait {
            if case .failed("bad", let error) = $0 { error.kind == .invalidRequest } else { false }
        })
        let request = clone()
        try h.pipe.send(.synthesize(WorkerJob(request: request)))
        _ = try #require(await h.out.wait {
            if case .result("r", let meta) = $0 { meta.modelID == .base06B } else { false }
        })
        #expect(recorder.received.current == [WorkerJob(request: try request.validated())])
        #expect(h.out.messages.contains(.firstAudio(id: "r")))
        try h.pipe.send(.shutdown)
        #expect(await h.task.value == 0)
    }
}
