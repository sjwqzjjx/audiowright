// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import Testing
@testable import AWInferenceProtocol

struct ProtocolTests {
    private func make(id: String = "r1", text: String = "你好", model: ModelID? = nil) -> SynthesisRequest {
        SynthesisRequest(id: id, text: text, voice: "Vivian", language: "Chinese", seed: 42, model: model)
    }

    @Test func requestRoundTripsThroughJSON() throws {
        for model in [nil, ModelID.qwen3CustomVoice1_7B] {
            let req = make(model: model)
            let data = try JSONEncoder().encode(req)
            #expect(try JSONDecoder().decode(SynthesisRequest.self, from: data) == req)
        }
    }

    @Test func validatedRejectsEmptyText() {
        #expect(throws: InferenceError.self) { try make(text: "  \n").validated() }
        do { _ = try make(text: "  \n").validated() } catch { #expect(error.kind == .invalidRequest) }
    }

    @Test func validatedRejectsTooLongText() throws {
        do { _ = try make(text: String(repeating: "字", count: 2001)).validated(); Issue.record("应抛错") }
        catch { #expect(error.kind == .invalidRequest) }
        _ = try make(text: String(repeating: "字", count: 2000)).validated()
    }

    @Test func validatedRejectsEmptyID() {
        do { _ = try make(id: "").validated(); Issue.record("应抛错") }
        catch { #expect(error.kind == .invalidRequest) }
    }

    @Test func validatedNormalizesVoiceAndLanguage() throws {
        let v = try make(text: "  你好 \n").validated()
        #expect(v.voice == "vivian")
        #expect(v.language == "chinese")
        #expect(v.text == "你好")
    }

    @Test func errorRoundTripsThroughJSON() throws {
        let err = InferenceError(.workerCrashed, "worker 退出")
        let data = try JSONEncoder().encode(err)
        #expect(try JSONDecoder().decode(InferenceError.self, from: data) == err)
    }
}
