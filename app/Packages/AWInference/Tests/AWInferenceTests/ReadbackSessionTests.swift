// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import Testing
import AWInferenceProtocol
import AWWorkerProtocol
@testable import AWInference

struct ReadbackSessionTests {
    @Test func preparesOnlyCompleteOfflineSnapshots() throws {
        let root = try TestModels.makeRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        let directory = root.appendingPathComponent("hub/models--mlx-community--Qwen3-ASR-0.6B-4bit/snapshots/test")
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        for name in ["config.json", "tokenizer_config.json", "model.safetensors", "vocab.json"] {
            try Data("x".utf8).write(to: directory.appendingPathComponent(name))
        }
        #expect(throws: InferenceError.self) { try ReadbackSession.prepareModel(root: root) }
        try Data("x".utf8).write(to: directory.appendingPathComponent("merges.txt"))
        for base in [root, root.appendingPathComponent("hub")] {
            let temp = try ReadbackSession.prepareModel(root: base)
            defer { try? FileManager.default.removeItem(at: temp) }
            #expect(try Data(contentsOf: temp.appendingPathComponent("model.safetensors")) == Data("x".utf8))
            try Data().write(to: temp.appendingPathComponent("tokenizer.json"))
            #expect(!FileManager.default.fileExists(atPath: directory.appendingPathComponent("tokenizer.json").path))
        }
    }

    @Test func sequentialReadbackIgnoresStaleMessagesAndRecoversFromBadAudio() async throws {
        let worker = FakeWorker(pid: 10)
        let session = ReadbackSession(worker: worker, timeout: .seconds(2))
        let file = URL(fileURLWithPath: "/tmp/test.wav")
        for index in 1...3 {
            let task = Task { try await session.transcribe(audio: file, language: "zh") }
            try #require(await worker.received.wait { $0.count == index })
            guard case .transcribe(let id, file.path, "zh") = worker.messages.last else {
                Issue.record("未收到回听请求")
                return
            }
            worker.emit(.transcript(id: "旧消息", text: "无效"))
            if index == 2 {
                let error = InferenceError(.invalidRequest, "缓存损坏")
                worker.emit(.failed(id: id, error: error))
                await #expect(throws: error) { try await task.value }
            } else {
                worker.emit(.transcript(id: id, text: "第\(index)句"))
                #expect(try await task.value == "第\(index)句")
            }
        }
        await session.close()
        #expect(worker.terminateCount == 1)
    }

    @Test func timeoutAndCancelStopTheWorker() async throws {
        for cancel in [true, false] {
            let worker = FakeWorker(pid: 11)
            let session = ReadbackSession(worker: worker, timeout: cancel ? .seconds(5) : .milliseconds(50))
            let task = Task { try await session.transcribe(audio: URL(fileURLWithPath: "/tmp/a.wav"), language: "en") }
            try #require(await worker.received.wait { !$0.isEmpty })
            if cancel {
                task.cancel()
                await #expect(throws: CancellationError.self) { try await task.value }
            } else {
                await #expect(throws: InferenceError(.timedOut, "本地回听超时，已停止。")) { try await task.value }
            }
            #expect(worker.terminateCount == 1)
        }
    }

    /// 显式提供已编译的本地工作进程、模型和 spike 样音目录时执行，不解析远程仓库。
    @Test(.enabled(if: ProcessInfo.processInfo.environment["AW_READBACK_WORKER"] != nil))
    func realBilingualReadback() async throws {
        let env = ProcessInfo.processInfo.environment
        let binary = try #require(env["AW_READBACK_WORKER"])
        let root = try #require(env["AW_MODELS_DIR"])
        let fixtures = URL(fileURLWithPath: try #require(env["AW_READBACK_FIXTURES"]))
        let session = try ReadbackSession(executable: URL(fileURLWithPath: binary), modelsRoot: URL(fileURLWithPath: root))
        for language in ["zh", "en"] {
            let base = fixtures.appendingPathComponent("ref-\(language)")
            let expected = try String(contentsOf: base.appendingPathExtension("txt"), encoding: .utf8)
            let text = try await session.transcribe(audio: base.appendingPathExtension("wav"), language: language)
            let reference = expected.trimmingCharacters(in: .whitespacesAndNewlines)
            #expect(text == reference)
            #expect(ReadbackComparison(spoken: reference, transcript: text).issues.isEmpty)
            let wrong = language == "zh"
                ? reference.replacingOccurrences(of: "风", with: "雨")
                : reference.replacingOccurrences(of: "wind", with: "rain")
            #expect(ReadbackComparison(spoken: wrong, transcript: text).issues.first?.kind == .substitution)
        }
        await session.close()
    }
}
