// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// 端到端冒烟：Rust render_batch → XpcTtsEngine → 真推理服务。没有 AW_MODELS_DIR 时跳过。

import AWCore
import AWInference
import AWInferenceProtocol
import XCTest
@testable import Audiowright

/// 记录 render_batch 推送的事件（回调必须立即返回）。
private final class EventRecorder: CoreEventListener, @unchecked Sendable {
    private let lock = NSLock()
    private var recorded: [CoreEvent] = []

    var events: [CoreEvent] { lock.withLock { recorded } }

    func onEvent(event: CoreEvent) {
        lock.withLock { recorded.append(event) }
    }
}

final class RenderBatchEndToEndTests: XCTestCase {
    override func setUp() async throws {
        _ = try LiveService.requireModels()
        await LiveService.killLeftovers()
    }

    override func tearDown() async throws {
        await LiveService.killLeftovers()
    }

    func testRenderBatchThroughRealService() async throws {
        let modelsRoot = try LiveService.requireModels()
        // 内存上限按本机默认（用户设置/物理内存），模型目录用测试传入的 AW_MODELS_DIR
        let config = InferenceConfiguration.current()
        XCTAssertEqual(config.modelsRoot, modelsRoot)
        let client = InferenceClient(config: { config })
        let status = try await client.status()
        let model = try XCTUnwrap(status.modelID)
        let snapshot = try XCTUnwrap(ModelCatalog(root: URL(fileURLWithPath: modelsRoot)).find(model)?.directory.lastPathComponent)
        XCTAssertGreaterThan(status.lanes, 0)

        let chinese = try LiveService.sentences().filter { $0.lang == "Chinese" }
        XCTAssertFalse(chinese.isEmpty)
        let items = chinese.map {
            RenderItem(text: $0.text, voiceId: "qwen3:\($0.voiceName)", language: $0.lang.lowercased(), seed: 42)
        }
        let recorder = EventRecorder()
        let results = await renderBatch(engine: XpcTtsEngine(client: client), listener: recorder, items: items,
                                        concurrency: UInt32(status.lanes), cancel: CancelToken())

        XCTAssertEqual(results.count, items.count)
        for (position, result) in results.enumerated() {
            XCTAssertEqual(result.index, UInt32(position))
            XCTAssertNil(result.error, "第 \(position) 句：\(String(describing: result.error))")
            let audio = try XCTUnwrap(result.audio, "第 \(position) 句没有音频")
            XCTAssertGreaterThan(audio.sampleCount, 0)
            XCTAssertEqual(audio.modelId, model.rawValue + "@" + snapshot)
        }
        XCTAssertEqual(recorder.events.count, items.count)
        print("M1-INFO render_batch \(items.count) 句，模型 \(model.rawValue) × \(status.lanes)")
    }
}
