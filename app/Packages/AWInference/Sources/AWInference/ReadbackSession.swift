// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import AWInferenceProtocol
import AWWorkerProtocol

/// 一次手动回听独占一个本地进程。关闭面板或取消时释放识别模型。
public actor ReadbackSession {
    private let worker: any WorkerHandle
    private let timeout: Duration
    private let temporaryDirectory: URL?
    private var busy = false
    private var closed = false

    public init(executable: URL, modelsRoot: URL, timeout: Duration = .seconds(180)) throws {
        let directory = try Self.prepareModel(root: modelsRoot)
        do {
            var environment = ProcessInfo.processInfo.environment
            environment["HF_HUB_OFFLINE"] = "1"
            worker = try ProcessWorkerLauncher(executable: executable,
                arguments: ["--readback", directory.path], environment: environment).launch()
        } catch {
            try? FileManager.default.removeItem(at: directory)
            throw InferenceError(.serviceUnavailable, "无法启动本地回听进程。")
        }
        self.temporaryDirectory = directory
        self.timeout = timeout
    }

    init(worker: any WorkerHandle, timeout: Duration) {
        self.worker = worker
        self.timeout = timeout
        temporaryDirectory = nil
    }

    deinit {
        if !closed { worker.terminate() }
        if let temporaryDirectory { try? FileManager.default.removeItem(at: temporaryDirectory) }
    }

    public func close() {
        guard !closed else { return }
        closed = true
        worker.terminate()
    }

    /// 首句期限含加载时间。超时、崩溃、取消后不复用此进程，单个缓存损坏仍可继续下一句。
    public func transcribe(audio: URL, language: String) async throws -> String {
        try Task.checkCancellation()
        guard !closed, !busy, audio.isFileURL else {
            throw InferenceError(.invalidRequest, "请在回听进程空闲时提供本地音频。")
        }
        busy = true
        defer { busy = false }
        let id = UUID().uuidString
        worker.send(.transcribe(id: id, path: audio.path, language: language))
        do {
            let result = try await Self.receive(worker.events, id: id, timeout: timeout)
            try Task.checkCancellation()
            return result
        } catch let error as InferenceError where error.kind == .invalidRequest {
            throw error
        } catch {
            close()
            try Task.checkCancellation()
            throw error
        }
    }

    private static func receive(_ events: AsyncStream<WorkerEvent>, id: String, timeout: Duration) async throws -> String {
        try await withThrowingTaskGroup(of: String.self) { group in
            group.addTask {
                for await event in events {
                    guard case .message(let message, _) = event else { break }
                    switch message {
                    case .transcript(id, let text): return text
                    case .failed(id, let error): throw error
                    case .loadFailed(let message): throw InferenceError(.modelLoadFailed, message)
                    default: continue
                    }
                }
                throw InferenceError(.workerCrashed, "本地回听进程提前退出。")
            }
            group.addTask {
                try await Task.sleep(for: timeout)
                throw InferenceError(.timedOut, "本地回听超时，已停止。")
            }
            defer { group.cancelAll() }
            return try await group.next()!
        }
    }

    /// 上游会根据词表补写 tokenizer.json。临时目录只链接现有快照，避免改写用户模型或复制权重。
    static func prepareModel(root: URL) throws -> URL {
        guard let (snapshot, files) = ModelCatalog(root: root).recognizer() else {
            throw InferenceError(.modelNotFound, "请在模型目录中放入完整的 Qwen3-ASR-0.6B-4bit 本地快照。")
        }
        let fm = FileManager.default
        let directory = fm.temporaryDirectory.appendingPathComponent("aw-asr-\(UUID().uuidString)")
        try fm.createDirectory(at: directory, withIntermediateDirectories: false)
        do {
            for file in files {
                try fm.createSymbolicLink(at: directory.appendingPathComponent(file),
                                          withDestinationURL: snapshot.appendingPathComponent(file))
            }
            return directory
        } catch {
            try? fm.removeItem(at: directory)
            throw error
        }
    }
}

extension ModelCatalog {
    /// 回听识别用的快照。设置页的“已安装”也看它。
    public var speechRecognizer: URL? { recognizer()?.snapshot }

    /// 第一个文件齐全的快照和要用到的文件。
    func recognizer() -> (snapshot: URL, files: [String])? {
        let fm = FileManager.default
        let required = ["config.json", "tokenizer_config.json", "model.safetensors"]
        for snapshot in snapshots(for: "mlx-community/Qwen3-ASR-0.6B-4bit") {
            func present(_ name: String) -> Bool {
                let path = snapshot.appendingPathComponent(name).resolvingSymlinksInPath().path
                guard fm.isReadableFile(atPath: path), let attributes = try? fm.attributesOfItem(atPath: path),
                      attributes[.type] as? FileAttributeType == .typeRegular,
                      let size = attributes[.size] as? NSNumber else { return false }
                return size.intValue > 0
            }
            let files = required + (present("tokenizer.json") ? ["tokenizer.json"] : ["vocab.json", "merges.txt"])
            if files.allSatisfy(present) { return (snapshot, files) }
        }
        return nil
    }
}
