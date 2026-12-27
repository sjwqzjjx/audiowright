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

    func testInstructIsForwarded() throws {
        let req = TtsRequest(text: "出去！", voiceId: "qwen3:eric", language: "chinese", seed: 7,
                             instruct: "用非常生气、怒气冲冲的语气说")
        let out = try XpcTtsEngine.request(from: req, id: "x")
        XCTAssertEqual(out.instruct, "用非常生气、怒气冲冲的语气说")
        XCTAssertNil(try XpcTtsEngine.request(from: TtsRequest(text: "a", voiceId: "qwen3:eric", language: "chinese",
                                                               seed: 1), id: "y").instruct)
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

    func testOutputIsMappedToAudio() throws {
        let pcm = Data([1, 2, 3, 4])
        let audio = try XpcTtsEngine.audio(from: Self.output(sampleRate: 24000, pcm: pcm))
        XCTAssertEqual(audio.sampleRate, 24000)
        XCTAssertEqual(audio.modelId, ModelID.qwen3CustomVoice0_6B.rawValue)
        XCTAssertEqual(audio.pcmF32le, pcm)
    }

    /// 采样率为负或超出 UInt32：抛 Failed，不能 trap 把 App 带崩。
    func testInvalidSampleRateIsFailed() {
        for rate in [-1, Int(UInt32.max) + 1] {
            XCTAssertThrowsError(try XpcTtsEngine.audio(from: Self.output(sampleRate: rate, pcm: Data()))) { error in
                guard case EngineError.Failed(let message) = error else {
                    return XCTFail("应为 Failed：\(error)")
                }
                XCTAssertTrue(message.contains("\(rate)"), message)
            }
        }
    }

    private static func output(sampleRate: Int, pcm: Data) -> SynthesisOutput {
        SynthesisOutput(pcm: pcm, metadata: SynthesisMetadata(sampleRate: sampleRate, modelID: .qwen3CustomVoice0_6B,
                                                               audioSeconds: 0, generationSeconds: 0,
                                                               workerPeakMemoryMB: 0))
    }

    func testErrorMapping() {
        let unavailable: [InferenceError.Kind] = [.serviceUnavailable, .modelNotFound, .modelLoadFailed, .workerCrashed]
        let failed: [InferenceError.Kind] = [.invalidRequest, .unsupportedVoice, .unsupportedLanguage, .synthesisFailed]
        XCTAssertEqual(unavailable.count + failed.count + 2, 10)  // InferenceError.Kind 共 10 种
        XCTAssertEqual(XpcTtsEngine.engineError(from: InferenceError(.cancelled, "x")), .Cancelled)
        XCTAssertEqual(XpcTtsEngine.engineError(from: InferenceError(.timedOut, "合成超时，工作进程已回收")),
                       .TimedOut(message: "合成超时，工作进程已回收"))
        for kind in unavailable {
            XCTAssertEqual(XpcTtsEngine.engineError(from: InferenceError(kind, "msg")),
                           .Unavailable(message: "msg"))
        }
        for kind in failed {
            XCTAssertEqual(XpcTtsEngine.engineError(from: InferenceError(kind, "msg")),
                           .Failed(message: "msg"))
        }
    }

    /// 设置里选过的模型目录要生效，启动脚本传的环境变量只是默认值；测试里反过来。
    func testChosenModelsDirectoryWinsOutsideTests() {
        let env = ["AW_MODELS_DIR": "/tmp/x"]
        XCTAssertEqual(InferenceConfiguration.modelsRoot(userValue: "/tmp/选的", environment: env, isTestHost: false), "/tmp/选的")
        XCTAssertEqual(InferenceConfiguration.modelsRoot(userValue: nil, environment: env, isTestHost: false), "/tmp/x")
        XCTAssertEqual(InferenceConfiguration.modelsRoot(userValue: "/tmp/选的", environment: env, isTestHost: true), "/tmp/x")
        XCTAssertEqual(InferenceConfiguration.modelsRoot(userValue: "/tmp/选的", environment: [:], isTestHost: true), "/tmp/选的")
    }

    func testConfigurationUsesEnvironmentFirstInTests() throws {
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

    func testConfigurationMaxLanes() throws {
        let defaults = try XCTUnwrap(UserDefaults(suiteName: "aw.test.lanes"))
        defer { defaults.removePersistentDomain(forName: "aw.test.lanes") }
        func lanes() -> Int {
            InferenceConfiguration.current(environment: [:], defaults: defaults, physicalMemoryBytes: 16 << 30).maxLanes
        }
        XCTAssertEqual(lanes(), 2)
        defaults.set(4, forKey: InferenceSettings.maxLanesKey)
        XCTAssertEqual(lanes(), 4)
        defaults.set(1, forKey: InferenceSettings.maxLanesKey)
        XCTAssertEqual(lanes(), 1)
        defaults.set(99, forKey: InferenceSettings.maxLanesKey)
        XCTAssertEqual(lanes(), 4)
        defaults.set(0, forKey: InferenceSettings.maxLanesKey)
        XCTAssertEqual(lanes(), 1)
    }
}
