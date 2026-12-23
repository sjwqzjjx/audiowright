// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AVFoundation
import Darwin
import Foundation
import AWInferenceProtocol

/// 两个模型都只启动短生命周期的独立进程。工具来自服务包，不在用户的模型目录里执行程序。
public struct GenerationTools: Sendable {
    let directory: URL
    let timeout: Duration

    public init(directory: URL, timeout: Duration = .seconds(240)) {
        self.directory = directory
        self.timeout = timeout
    }

    /// 推理服务启动时调用：结束上次异常退出遗留的生成进程，删掉它们的临时目录。
    public static func cleanStale() { GenerationWorkspace.cleanStale() }

    func executable(_ name: String) throws -> URL {
        let file = directory.appendingPathComponent(name)
        guard FileManager.default.isExecutableFile(atPath: file.path) else {
            throw InferenceError(.modelLoadFailed, "当前安装未包含 \(name)，仍可使用素材库或导入音频。")
        }
        return file
    }
}

struct GenerationProcess {
    let tools: GenerationTools
    let request: GenerationRequest
    let snapshot: URL

    static let lm = "acestep-5Hz-lm-1.7B-Q8_0.gguf"
    static let dit = "acestep-v15-turbo-Q4_K_M.gguf"
    static let steps = 100
    static let cacheMB = 512
    static let maxSeq = 4096
    static let vaeChunk = 512

    /// 在独立线程上限时扫描快照：外置盘卡住时取消立即生效，也不占用调度者。
    static func resolve(_ request: GenerationRequest, root: URL, tools: GenerationTools) async throws -> Self {
        let music = request.mode == .music
        let names = music ? ["ace-lm", "ace-synth"] : ["aw-sfx-worker"]
        for name in names { _ = try tools.executable(name) }
        let files = music ? [lm, dit, "Qwen3-Embedding-0.6B-Q8_0.gguf", "vae-BF16.gguf"] :
            ["model_index.json", "mlx/dit.safetensors", "mlx/vae.safetensors",
             "text_encoder/model-00001-of-00002.safetensors", "text_encoder/model-00002-of-00002.safetensors",
             "tokenizer/tokenizer.json", "tokenizer/tokenizer_config.json"]
        let base = request.modelsRoot.map(ModelScanner.url) ?? root
        let repository = request.mode.repository
        let found = try await BlockingIO.run { () -> URL? in
            let candidates = [base, base.appendingPathComponent("cache")].flatMap {
                ModelCatalog(root: $0).snapshots(for: repository)
            }
            return candidates.first { folder in
                files.allSatisfy { FileManager.default.isReadableFile(atPath: folder.appendingPathComponent($0).path) }
            }
        }
        guard let snapshot = found else {
            throw InferenceError(.modelNotFound, "未找到完整的 \(request.mode.repository) 快照。可选取本地模型缓存目录或使用素材库。")
        }
        return Self(tools: tools, request: request, snapshot: snapshot)
    }

    /// 只链接模型需要的文件。HF 原始相对链接在复制到临时目录后会失效。
    private static func stageMoss(_ snapshot: URL, in work: URL) throws {
        let fm = FileManager.default
        for component in ["mlx", "text_encoder", "tokenizer"] {
            let source = snapshot.appendingPathComponent(component)
            let target = work.appendingPathComponent(component)
            try fm.createDirectory(at: target, withIntermediateDirectories: false)
            let files = try fm.contentsOfDirectory(at: source, includingPropertiesForKeys: nil, options: .skipsHiddenFiles)
            for file in files where ["safetensors", "json", "txt"].contains(file.pathExtension) {
                try fm.createSymbolicLink(at: target.appendingPathComponent(file.lastPathComponent),
                                          withDestinationURL: file.resolvingSymlinksInPath())
            }
        }
        try fm.createSymbolicLink(at: work.appendingPathComponent("model_index.json"),
                                  withDestinationURL: snapshot.appendingPathComponent("model_index.json"))
        let config = work.appendingPathComponent("tokenizer/config.json")
        if !fm.fileExists(atPath: config.path) {
            try Data(#"{"model_type":"qwen3"}"#.utf8).write(to: config, options: .withoutOverwriting)
        }
    }

    func generate() async throws -> GeneratedAudio {
        try Task.checkCancellation()
        let workspace = try GenerationWorkspace()
        let work = workspace.url
        defer { workspace.remove() }
        let start = ContinuousClock.now
        let deadline = start + tools.timeout
        let wav = work.appendingPathComponent("request00.wav")
        let peak: Int
        var params: [String: Any] = ["prompt": request.prompt, "seed": request.seed, "seconds": request.seconds]
        switch request.mode {
        case .music:
            let input: [String: Any] = [
                "caption": request.prompt, "lyrics": "[Instrumental]", "duration": request.seconds,
                "vocal_language": "unknown", "seed": request.seed, "lm_seed": request.seed,
                "output_format": "wav16", "lm_model": Self.lm, "synth_model": Self.dit
            ]
            try JSONSerialization.data(withJSONObject: input).write(to: work.appendingPathComponent("request.json"))
            let lm = try await run("ace-lm", ["--models", snapshot.path, "--request", "request.json",
                                              "--max-seq", String(Self.maxSeq)], in: workspace, until: deadline)
            let synth = try await run("ace-synth", ["--models", snapshot.path, "--request", "request0.json",
                                                    "--vae-chunk", String(Self.vaeChunk)], in: workspace, until: deadline)
            peak = max(lm, synth)
            params.merge(input) { _, value in value }
            params["maxSequence"] = Self.maxSeq
            params["vaeChunk"] = Self.vaeChunk
        case .soundEffect:
            let snapshot = snapshot
            try await BlockingIO.run { try Self.stageMoss(snapshot, in: work) }
            // 描述可能来自书稿。命令行参数对本机其他用户可见，所以写进只有本人可读的目录。
            let prompt = work.appendingPathComponent("prompt.txt")
            try Data(request.prompt.utf8).write(to: prompt)
            peak = try await run("aw-sfx-worker", [
                "--model", work.path, "--prompt-file", prompt.path, "--seconds", String(request.seconds),
                "--seed", String(request.seed), "--steps", String(Self.steps), "--cache-limit-mb", String(Self.cacheMB),
                "--out", wav.path
            ], in: workspace, until: deadline)
            params["steps"] = Self.steps
            params["cacheLimitMB"] = Self.cacheMB
        }
        try Task.checkCancellation()
        let size = try wav.resourceValues(forKeys: [.fileSizeKey, .isRegularFileKey, .isSymbolicLinkKey])
        guard size.isRegularFile == true, size.isSymbolicLink != true, let count = size.fileSize,
              (44...16_777_216).contains(count) else {
            throw InferenceError(.synthesisFailed, "生成的音频文件无效或过大。")
        }
        let audio = try AVAudioFile(forReading: wav)
        let rate = audio.fileFormat.sampleRate
        let seconds = Double(audio.length) / rate
        guard rate == 48_000, (1...2).contains(audio.fileFormat.channelCount),
              seconds > 0, abs(seconds - Double(request.seconds)) <= 1 else {
            throw InferenceError(.synthesisFailed, "生成的音频时长或格式不符合请求。")
        }
        let wavData = try Data(contentsOf: wav)
        params["sampleRate"] = Int(rate)
        params["channels"] = audio.fileFormat.channelCount
        let data = try JSONSerialization.data(withJSONObject: params, options: [.sortedKeys])
        let elapsed = (ContinuousClock.now - start).components
        let metadata = GenerationMetadata(
            modelVersion: "\(request.mode.repository)@\(snapshot.lastPathComponent)",
            parameters: String(decoding: data, as: UTF8.self), audioSeconds: seconds,
            wallSeconds: Double(elapsed.seconds) + Double(elapsed.attoseconds) / 1e18, peakMB: peak)
        return GeneratedAudio(wav: wavData, metadata: metadata)
    }

    /// 不经 shell，子进程不继承账户凭据。取消、超时和超额时等进程真正退出再退还预算。
    /// 推理服务自己退出时由看护进程结束工具。
    private func run(_ name: String, _ arguments: [String], in workspace: GenerationWorkspace,
                     until deadline: ContinuousClock.Instant) async throws -> Int {
        try Task.checkCancellation()
        let process = Process()
        process.executableURL = try tools.executable(name)
        process.currentDirectoryURL = workspace.url
        process.arguments = arguments
        process.environment = ["HF_HUB_OFFLINE": "1", "TRANSFORMERS_OFFLINE": "1", "TMPDIR": workspace.url.path]
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        let watchdog = try ChildGuard()
        defer { watchdog.finish() }
        try process.run()
        var peak = 0
        do {
            try watchdog.protect(process.processIdentifier)
            try workspace.record(tool: process.processIdentifier)
            while process.isRunning {
                let mb = Self.peakMemory(process.processIdentifier)
                peak = max(peak, mb)
                guard peak <= MemoryBudget.generationPeakMB(request.mode) else {
                    throw InferenceError(.synthesisFailed, "生成进程超出预留内存，已停止。可改用素材库。")
                }
                guard ContinuousClock.now < deadline else {
                    throw InferenceError(.timedOut, "\(name) 生成超时，已停止。")
                }
                try await Task.sleep(for: .milliseconds(40))
            }
        } catch {
            if process.isRunning { kill(process.processIdentifier, SIGKILL) }
            await Task.detached { process.waitUntilExit() }.value
            throw error
        }
        try Task.checkCancellation()
        guard process.terminationStatus == 0 else {
            throw InferenceError(.workerCrashed, "\(name) 未完成生成（状态 \(process.terminationStatus)），请检查本地模型。")
        }
        return peak
    }

    private static func peakMemory(_ pid: pid_t) -> Int {
        var usage = rusage_info_v4()
        let result = withUnsafeMutablePointer(to: &usage) { pointer in
            pointer.withMemoryRebound(to: rusage_info_t?.self, capacity: 1) {
                proc_pid_rusage(pid, RUSAGE_INFO_V4, $0)
            }
        }
        guard result == 0 else { return 0 }
        return Int(max(usage.ri_lifetime_max_phys_footprint, usage.ri_phys_footprint) / 1_048_576)
    }
}
