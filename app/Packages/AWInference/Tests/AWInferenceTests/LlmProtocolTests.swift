// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import Testing
import AWInferenceProtocol
import AWWorkerProtocol

struct LlmProtocolTests {
    /// 含中文、转义字符，字段顺序是 b 在 a 前：经 JSON 往返后顺序会乱，原样字符串不能乱。
    static let trickySchema = #"{"type":"object","properties":{"b":{"const":"引号\"与\n换行"},"a":{"type":"integer"}},"required":["b","a"]}"#

    private func make(id: String = "l1", user: String = "第一句。", schema: String = trickySchema,
                      maxTokens: Int = 512, temperature: Double = 0.3) -> LlmRequest {
        LlmRequest(id: id, system: "你是选角助手", user: user, schemaJSON: schema,
                   maxTokens: maxTokens, temperature: temperature, seed: 42, model: nil)
    }

    @Test func llmRequestRoundTrip() throws {
        for model in [nil, LlmModelID.qwen3_1_7B] {
            var req = make()
            req.model = model
            let data = try JSONEncoder().encode(req)
            #expect(try JSONDecoder().decode(LlmRequest.self, from: data) == req)
        }
    }

    @Test func llmRequestKeepsSchemaBytes() throws {
        let req = make()
        let job = LlmJob(id: req.id, system: req.system, user: req.user, schemaJSON: req.schemaJSON,
                         maxTokens: req.maxTokens, temperature: req.temperature, seed: req.seed)
        var decoder = FrameDecoder()
        let frames = try decoder.append(try FrameCodec.encode(SchedulerToWorker.complete(job)))
        let decoded = try FrameCodec.decode(SchedulerToWorker.self, from: try #require(frames.first))
        guard case .complete(let back) = decoded else { Issue.record("应是 complete"); return }
        #expect(Array(back.schemaJSON.utf8) == Array(Self.trickySchema.utf8))
        // XPC 那一层也是 JSONEncoder 编码整个请求
        let viaXPC = try JSONDecoder().decode(LlmRequest.self, from: try JSONEncoder().encode(req))
        #expect(Array(viaXPC.schemaJSON.utf8) == Array(Self.trickySchema.utf8))
    }

    @Test func llmRequestValidation() throws {
        let bad: [LlmRequest] = [
            make(id: ""), make(user: "  \n"), make(maxTokens: 0), make(maxTokens: 9000),
            make(temperature: 3), make(temperature: -0.1), make(schema: "[1,2]"), make(schema: "  "),
            make(user: String(repeating: "字", count: 100_000)),
        ]
        for req in bad {
            do { _ = try req.validated(); Issue.record("应拒绝：\(req.id) \(req.maxTokens) \(req.temperature)") }
            catch { #expect(error.kind == .invalidRequest) }
        }
        let good = make()
        #expect(try good.validated() == good)
    }

    @Test func serviceStatusDecodesWithoutLlmFields() throws {
        let old = #"{"configured":true,"modelID":"qwen3-tts-0.6b-customvoice-8bit","lanes":1,"queued":0,"workers":[]}"#
        let status = try JSONDecoder().decode(ServiceStatus.self, from: Data(old.utf8))
        #expect(status.llmWorker == nil)
        #expect(status.llmModelID == nil)
        #expect(status.llmQueued == 0)
        var full = status
        full.llmWorker = LlmWorkerStatus(pid: 9, modelID: .qwen3_4B, state: .busy, peakMemoryMB: 2000)
        full.llmModelID = .qwen3_4B
        full.llmQueued = 2
        full.llmDegradedReason = "缺少 4B 模型，已改用 1.7B"
        #expect(try JSONDecoder().decode(ServiceStatus.self, from: JSONEncoder().encode(full)) == full)
    }

    @Test func completedFrameCarriesTextInPayload() throws {
        let meta = LlmMetadata(modelID: .qwen3_1_7B, promptTokens: 10, outputTokens: 5,
                               generationSeconds: 0.5, workerPeakMemoryMB: 1500)
        let text = #"{"名字":"孙悟空"}"#
        var decoder = FrameDecoder()
        let frames = try decoder.append(try FrameCodec.encode(WorkerToScheduler.completed(id: "l1", metadata: meta),
                                                              payload: Data(text.utf8)))
        let frame = try #require(frames.first)
        #expect(try FrameCodec.decode(WorkerToScheduler.self, from: frame) == .completed(id: "l1", metadata: meta))
        #expect(String(decoding: frame.payload, as: UTF8.self) == text)
    }

    @Test func llmModelRepos() {
        #expect(LlmModelID.qwen3_4B.huggingFaceRepo == "mlx-community/Qwen3-4B-Instruct-2507-4bit")
        #expect(LlmModelID.qwen3_1_7B.huggingFaceRepo == "mlx-community/Qwen3-1.7B-4bit")
    }
}
