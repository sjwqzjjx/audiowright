// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWInference
import AWInferenceProtocol
import XCTest
@testable import Audiowright

/// 只使用本地模型生成参考样音，不读取用户的录音。通过真实 XPC 服务验证调度与 MLX 推理。
final class VoiceInferenceIntegrationTests: XCTestCase {
    private let referenceText = "清晨的阳光落在窗台上，我打开窗户，听见远处传来一阵清脆的鸟鸣。"
    private let targetText = "小河弯弯，绕过了安静的村庄。"
    private let bright = "年轻女性，声音明亮、柔和，语气轻快。"
    private let deep = "中年男性，浑厚低沉的声音，缓慢而沉稳。"
    private var client: InferenceClient?
    private var revisions: [ModelID: String] = [:]

    override func tearDown() async throws {
        _ = try? await client?.unloadIdleWorkers()
        client = nil
    }

    private func connect(requiring models: [ModelID]) throws -> InferenceClient {
        let root = try LiveService.requireModels()
        let catalog = ModelCatalog(root: URL(fileURLWithPath: root))
        for model in models {
            do {
                let installed = try catalog.resolve(limitMB: 8192, requested: model)
                revisions[model] = installed.info.directory.lastPathComponent
            } catch where error.kind == .modelNotFound {
                throw XCTSkip("本机未安装 \(model.huggingFaceRepo)")
            }
        }
        let client = LiveService.makeClient(modelsRoot: root, limit: MemoryLimitBox(8192), maxLanes: MaxLanesBox(1))
        self.client = client
        return client
    }

    private func render(_ client: InferenceClient, model: ModelID, voice: String = "",
                        prompt: String? = nil, reference: Data? = nil, seed: UInt64 = 17) async throws -> Data {
        let request = SynthesisRequest(id: UUID().uuidString, text: reference == nil ? referenceText : targetText,
                                       voice: voice, language: "chinese", seed: seed, model: model,
                                       referencePCM: reference, referenceText: reference == nil ? nil : referenceText,
                                       designPrompt: prompt, foreground: true)
        let output = try await client.synthesize(request)
        XCTAssertEqual(output.metadata.modelID, model)
        XCTAssertEqual(output.metadata.modelRevision, try XCTUnwrap(revisions[model]))
        XCTAssertEqual(output.metadata.sampleRate, 24_000)
        XCTAssertEqual(output.pcm.count % 4, 0)
        let samples = LiveService.samples(output.pcm)
        XCTAssertEqual(Double(samples.count) / 24_000, output.metadata.audioSeconds, accuracy: 1e-6)
        XCTAssertTrue(samples.allSatisfy(\.isFinite))
        XCTAssertTrue(samples.contains { abs($0) > 0.001 })
        return output.pcm
    }

    private func assertDifferent(_ a: Data, _ b: Data) {
        XCTAssertTrue(a.count != b.count || LiveService.maxAbsDiff(LiveService.samples(a), LiveService.samples(b)) > 1e-3)
    }

    func testBase06BChangesWithReferenceOnly() async throws {
        let client = try connect(requiring: [.qwen3CustomVoice0_6B, .base06B])
        let a = try await render(client, model: .qwen3CustomVoice0_6B, voice: "vivian")
        let b = try await render(client, model: .qwen3CustomVoice0_6B, voice: "ryan")
        let first = try await render(client, model: .base06B, reference: a)
        let second = try await render(client, model: .base06B, reference: b)
        assertDifferent(first, second)
        let repeated = try await render(client, model: .base06B, reference: a)
        XCTAssertEqual(repeated.count, first.count)
        XCTAssertLessThan(LiveService.maxAbsDiff(LiveService.samples(first), LiveService.samples(repeated)), 1e-3)
    }

    func testVoiceDesignChangesWithDescriptionAndSeed() async throws {
        let client = try connect(requiring: [.voiceDesign17B])
        let first = try await render(client, model: .voiceDesign17B, prompt: bright)
        let otherDescription = try await render(client, model: .voiceDesign17B, prompt: deep)
        let otherSeed = try await render(client, model: .voiceDesign17B, prompt: bright, seed: 18)
        assertDifferent(first, otherDescription)
        assertDifferent(first, otherSeed)
    }

    func testDesignedAudioFeedsBase17B() async throws {
        let client = try connect(requiring: [.voiceDesign17B, .base17B])
        let a = try await render(client, model: .voiceDesign17B, prompt: bright)
        let b = try await render(client, model: .voiceDesign17B, prompt: deep)
        let first = try await render(client, model: .base17B, reference: a)
        let second = try await render(client, model: .base17B, reference: b)
        assertDifferent(first, second)
        assertDifferent(a, first)
        assertDifferent(b, second)
    }
}
