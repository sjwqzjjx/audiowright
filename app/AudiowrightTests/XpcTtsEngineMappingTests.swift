// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import AWInferenceProtocol
import XCTest
@testable import Audiowright

final class XpcTtsEngineMappingTests: XCTestCase {
    func testQwen3PrefixIsStripped() throws {
        let req = TtsRequest(text: "你好", voiceId: "qwen3:vivian", language: "zh", seed: 42)
        let out = try XpcTtsEngine.request(from: req, id: "r1")
        XCTAssertEqual(out.id, "r1")
        XCTAssertEqual(out.text, "你好")
        XCTAssertEqual(out.voice, "vivian")
        XCTAssertEqual(out.language, "zh")
        XCTAssertEqual(out.seed, 42)
        XCTAssertNil(out.model)
    }

    func testOtherPrefixIsUnavailable() {
        let req = TtsRequest(text: "hi", voiceId: "cloud:x", language: "en", seed: 1)
        XCTAssertThrowsError(try XpcTtsEngine.request(from: req, id: "r2")) { error in
            guard case EngineError.Unavailable(let message) = error else {
                return XCTFail("应为 Unavailable：\(error)")
            }
            XCTAssertTrue(message.hasPrefix("不支持的声音："), message)
        }
    }

    func testErrorMapping() {
        let unavailable: [InferenceError.Kind] = [.serviceUnavailable, .modelNotFound, .modelLoadFailed, .workerCrashed]
        let failed: [InferenceError.Kind] = [.invalidRequest, .unsupportedVoice, .unsupportedLanguage, .synthesisFailed]
        XCTAssertEqual(unavailable.count + failed.count + 1, 9)  // InferenceError.Kind 共 9 种
        XCTAssertEqual(XpcTtsEngine.engineError(from: InferenceError(.cancelled, "x")), .Cancelled)
        for kind in unavailable {
            XCTAssertEqual(XpcTtsEngine.engineError(from: InferenceError(kind, "msg")),
                           .Unavailable(message: "\(kind.rawValue): msg"))
        }
        for kind in failed {
            XCTAssertEqual(XpcTtsEngine.engineError(from: InferenceError(kind, "msg")),
                           .Failed(message: "\(kind.rawValue): msg"))
        }
    }

    func testConfigurationUsesEnvironmentFirst() throws {
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "aw.test.env"))
        defer { defaults.removePersistentDomain(forName: "aw.test.env") }
        defaults.set("/tmp/from-defaults", forKey: InferenceSettings.modelsDirectoryKey)
        let config = InferenceConfiguration.current(
            environment: ["AW_MODELS_DIR": "/tmp/x"], defaults: defaults, physicalMemoryBytes: 16 << 30)
        XCTAssertEqual(config.modelsRoot, "/tmp/x")
        XCTAssertEqual(config.memoryLimitMB, 8192)
    }

    func testConfigurationMemoryFloor() throws {
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "aw.test.floor"))
        defer { defaults.removePersistentDomain(forName: "aw.test.floor") }
        defaults.set(1000, forKey: InferenceSettings.memoryLimitKey)
        let config = InferenceConfiguration.current(
            environment: [:], defaults: defaults, physicalMemoryBytes: 16 << 30)
        XCTAssertEqual(config.memoryLimitMB, 4096)
    }
}
