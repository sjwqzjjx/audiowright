// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AVFoundation
import AWInference
import AWInferenceProtocol
import Foundation
import Observation

struct StudioFailure: LocalizedError {
    let errorDescription: String?
    init(_ text: String) { errorDescription = text }
}

/// 音频、视频都只读取首条音轨。文件上限和解码后的帧上限分别检查。
enum VoiceCapture {
    static var executable: URL {
        Bundle.main.bundleURL.appendingPathComponent("Contents/XPCServices/InferenceService.xpc/Contents/MacOS/aw-tts-worker")
    }

    static let maxSeconds = 120
    private static let maxBytes = maxSeconds * 48_000 * 4
    /// 录音机自动停止的位置、有损格式的填充都会让时长略超上限。多出一秒以内的截掉，不当成错误。
    private static let toleranceBytes = 48_000 * 4

    /// App 启动时调用一次：删掉上次异常退出留下的录音和处理中间文件。
    static func cleanStaleRecordings() { VoiceTemporary.shared.cleanStale() }

    static func decode(_ url: URL) async throws -> Data {
        guard url.isFileURL else { throw StudioFailure("只接受本地文件。") }
        let asset = AVURLAsset(url: url)
        guard let track = try await asset.loadTracks(withMediaType: .audio).first else {
            throw StudioFailure("没有找到音轨。")
        }
        let reader = try AVAssetReader(asset: asset)
        let output = AVAssetReaderTrackOutput(track: track, outputSettings: [
            AVFormatIDKey: kAudioFormatLinearPCM, AVSampleRateKey: 48_000, AVNumberOfChannelsKey: 1,
            AVLinearPCMIsFloatKey: true, AVLinearPCMBitDepthKey: 32, AVLinearPCMIsBigEndianKey: false
        ])
        guard reader.canAdd(output) else { throw StudioFailure("无法解码此格式的声音。") }
        reader.add(output)
        guard reader.startReading() else { throw StudioFailure("无法读取音频。") }
        var result = Data()
        while let buffer = output.copyNextSampleBuffer() {
            try Task.checkCancellation()
            guard let block = CMSampleBufferGetDataBuffer(buffer) else { throw StudioFailure("无效音轨。") }
            let size = CMBlockBufferGetDataLength(block)
            guard size > 0, size <= maxBytes + toleranceBytes - result.count else {
                throw StudioFailure("请先截取两分钟以内的录音。")
            }
            let start = result.count
            result.count += size
            let status = result.withUnsafeMutableBytes { bytes in
                CMBlockBufferCopyDataBytes(block, atOffset: 0, dataLength: size, destination: bytes.baseAddress! + start)
            }
            guard status == noErr else { throw StudioFailure("音频读取不完整。") }
        }
        guard reader.status == .completed, result.count >= 3 * 48_000 * 4 else {
            throw StudioFailure("请使用至少 3 秒的完整音频。")
        }
        return result.count > maxBytes ? Data(result.prefix(maxBytes)) : result
    }

    static func read(_ url: URL, limit: Int) throws -> Data {
        let handle = try FileHandle(forReadingFrom: url)
        defer { try? handle.close() }
        guard try url.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile == true,
              let bytes = try handle.read(upToCount: limit + 1), !bytes.isEmpty, bytes.count <= limit else {
            throw StudioFailure("请使用非空文件，最大 \(limit / 1_048_576) MB。")
        }
        return bytes
    }

    static func process(_ url: URL, root: URL) async throws -> (Data, ReferenceReport) {
        let work = try VoiceTemporary.shared.makeWorkspace()
        defer { try? FileManager.default.removeItem(at: work) }
        // 用户选的文件可能在没有响应的外置盘上：限时读取，取消立即返回。
        let original = try await BlockingIO.run(timeout: .seconds(60), message: "读取文件超时，请检查所在磁盘后重试。") {
            try read(url, limit: 128 * 1_048_576)
        }
        let copy = work.appendingPathComponent("source").appendingPathExtension(url.pathExtension)
        try original.write(to: copy)
        let raw = try await decode(copy)
        let input = work.appendingPathComponent("input.wav")
        try WAV.float32(raw, sampleRate: 48_000).write(to: input)
        let output = work.appendingPathComponent("reference.json")
        try await runReference([root.path, input.path, output.path])
        return (original, try JSONDecoder().decode(ReferenceReport.self, from: Data(contentsOf: output)))
    }

    /// 处理进程从标准输入感知 App 是否还在：管道一关就自行退出，App 崩溃后不会留下孤儿。
    private static func runReference(_ paths: [String]) async throws {
        let worker = Process(), lifeline = Pipe()
        worker.executableURL = executable
        worker.arguments = ["--reference"] + paths
        worker.environment = ["HF_HUB_OFFLINE": "1"]
        worker.standardInput = lifeline
        worker.standardOutput = FileHandle.nullDevice
        try Task.checkCancellation()
        try worker.run()
        defer { try? lifeline.fileHandleForWriting.close() }
        do {
            let deadline = ContinuousClock.now + .seconds(120)
            while worker.isRunning {
                guard ContinuousClock.now < deadline else { throw StudioFailure("参考音处理超时。") }
                try await Task.sleep(for: .milliseconds(80))
            }
        } catch {
            await stop(worker)
            throw error
        }
        guard worker.terminationStatus == 0 else {
            throw StudioFailure("参考音处理失败，请检查本地模型，或更换至少 3 秒的清晰单人录音。")
        }
    }

    /// 等进程真正退出再返回，之后才能删它的文件、归还内存。卡在磁盘读取里的进程最多等两秒。
    private static func stop(_ worker: Process) async {
        kill(worker.processIdentifier, SIGKILL)
        await Task.detached {
            for _ in 0..<100 where worker.isRunning { try? await Task.sleep(for: .milliseconds(20)) }
        }.value
    }

    static func transcribe(_ wav: Data, language: String, root: URL) async throws -> String {
        let file = try VoiceTemporary.shared.file("wav")
        defer { try? FileManager.default.removeItem(at: file) }
        try wav.write(to: file, options: .atomic)
        let program = executable
        let session = try await BlockingIO.run { try ReadbackSession(executable: program, modelsRoot: root) }
        do {
            let text = try await session.transcribe(audio: file, language: language)
            await session.close()
            return text
        } catch {
            await session.close()
            throw error
        }
    }
}

@Observable @MainActor
final class VoiceRecorder {
    enum Purpose {
        case sample, statement
        var limit: Int { self == .statement ? 30 : VoiceCapture.maxSeconds }
    }
    private(set) var purpose: Purpose?
    /// 录到上限自动停下。已录的内容还在，等用户决定处理或放弃。
    private(set) var reachedLimit = false
    @ObservationIgnored private var recorder: AVAudioRecorder?
    @ObservationIgnored private var observer: FinishObserver?

    var status: String {
        guard let purpose else { return "" }
        return reachedLimit ? "已录满 \(purpose.limit) 秒，录音已停止" : "正在录音，最长 \(purpose.limit) 秒"
    }

    func begin(_ purpose: Purpose) async throws {
        guard await AVCaptureDevice.requestAccess(for: .audio) else {
            throw StudioFailure("请在系统设置中允许声剧坊使用麦克风。")
        }
        try Task.checkCancellation()
        let url = try VoiceTemporary.shared.file("wav")
        let recorder = try AVAudioRecorder(url: url, settings: [
            AVFormatIDKey: kAudioFormatLinearPCM, AVSampleRateKey: 24_000, AVNumberOfChannelsKey: 1,
            AVLinearPCMBitDepthKey: 16, AVLinearPCMIsFloatKey: false
        ])
        let observer = FinishObserver { [weak self] in self?.stoppedByItself() }
        recorder.delegate = observer
        guard recorder.record(forDuration: TimeInterval(purpose.limit)) else {
            try? FileManager.default.removeItem(at: url)
            throw StudioFailure("无法启动录音，请检查输入设备。")
        }
        start(purpose)
        self.recorder = recorder
        self.observer = observer
    }

    func start(_ purpose: Purpose) {
        self.purpose = purpose
        reachedLimit = false
    }

    /// 用户主动结束时 purpose 已清空，只有自动停止才算录满。
    func stoppedByItself() {
        if purpose != nil { reachedLimit = true }
    }

    func finish() -> URL? {
        let finished = recorder
        recorder = nil
        observer = nil
        purpose = nil
        reachedLimit = false
        finished?.delegate = nil
        finished?.stop()
        return finished?.url
    }

    func discard() {
        if let url = finish() { try? FileManager.default.removeItem(at: url) }
    }
}

private final class FinishObserver: NSObject, AVAudioRecorderDelegate {
    private let action: @MainActor @Sendable () -> Void
    init(_ action: @escaping @MainActor @Sendable () -> Void) { self.action = action }

    func audioRecorderDidFinishRecording(_ recorder: AVAudioRecorder, successfully flag: Bool) {
        let action = action
        Task { @MainActor in action() }
    }
}
