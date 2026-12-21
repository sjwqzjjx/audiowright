// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// 编码后的峰值（M2 段 F 审查 I2）：用真 AudioToolbox AAC 编码导出，再用 AVFoundation 解码回 PCM，
// 测编码前后的采样峰值和真峰值（BS.1770 的 4 倍过采样口径）。播客编码后须 ≤ -1 dBTP，ACX 编码后须 ≤ -3 dBFS。
// 解码结果比喂给编码器的 PCM 短 2112 个样本：那是导出时补在开头的零（AAC priming），解码时按 gapless 信息裁掉。

import AVFoundation
import AWCore
import AWInferenceProtocol
import XCTest
@testable import Audiowright

/// 峰值很尖的“类人声”：基频 110～170 Hz、同相谐波叠成的脉冲串（直到 11 kHz），按音节起伏，
/// 中间夹擦音样的噪声段。限幅器在播客和 ACX 档都会明显起作用。
final class PeakyEngine: TtsEngine, @unchecked Sendable {
    static let sampleRate = 24_000

    func synthesize(req: TtsRequest) async throws -> TtsAudio {
        let seed = req.text.unicodeScalars.reduce(UInt32(17)) { $0 &* 31 &+ $1.value }
        return TtsAudio(sampleRate: UInt32(Self.sampleRate), modelId: "qwen3-tts-0.6b-customvoice-8bit",
                        pcmF32le: Self.pcm(seed: seed))
    }

    static func pcm(seed: UInt32) -> Data {
        let n = Int(1.4 * Double(sampleRate))
        let f0 = 110.0 + Double(seed % 60)
        let harmonics = Int(11_000 / f0)
        var rng = seed
        var samples = [Float](repeating: 0, count: n)
        for i in 0..<n {
            let t = Double(i) / Double(sampleRate)
            let envelope = 0.5 + 0.5 * sin(2 * .pi * 4 * t + Double(seed % 7))
            var v = 0.0
            for k in 1...harmonics { v += sin(2 * .pi * f0 * Double(k) * t) / Double(k).squareRoot() }
            v *= 0.04 * envelope
            if (i / 2400) % 5 == 4 { // 每 0.5 s 有 0.1 s 擦音
                rng = rng &* 1_664_525 &+ 1_013_904_223
                v = 0.25 * (Double(rng >> 8) / Double(1 << 24) * 2 - 1)
            }
            samples[i] = Float(max(-1, min(1, v)))
        }
        return samples.withUnsafeBufferPointer { Data(buffer: $0) }
    }
}

/// 包一层真编码器，记下喂给它的 PCM（编码前）。
final class RecordingEncoder: AacFrameEncoder, @unchecked Sendable {
    private let inner = AacFrameEncoderAdapter()
    private let lock = NSLock()
    private var recorded: [Float] = []

    var pcm: [Float] { lock.withLock { recorded } }

    func begin(sampleRate: UInt32, channels: UInt32, bitrateKbps: UInt32) throws -> AacEncoderSetup {
        lock.withLock { recorded = [] }
        return try inner.begin(sampleRate: sampleRate, channels: channels, bitrateKbps: bitrateKbps)
    }

    func encode(pcmF32le: Data) throws -> [Data] {
        let floats = pcmF32le.withUnsafeBytes { raw in
            (0..<pcmF32le.count / 4).map { raw.loadUnaligned(fromByteOffset: $0 * 4, as: Float.self) }
        }
        lock.withLock { recorded.append(contentsOf: floats) }
        return try inner.encode(pcmF32le: pcmF32le)
    }

    func finish() throws -> [Data] { try inner.finish() }
}

final class SilentExportListener: ExportListener, @unchecked Sendable {
    func onProgress(progress: ExportProgress) {}
    func onFileFinished(file: ExportedFile) {}
}

/// 采样峰值与真峰值（dB）。真峰值按 BS.1770-4 附件 2 的做法：4 倍过采样，49 抽头 Hann 窗 sinc
/// 插值滤波（与 libebur128 / Rust 侧 ebur128 的读数口径相同，平台测的也是这个）。
enum PeakMeter {
    static func db(_ v: Double) -> Double { 20 * log10(max(v, 1e-12)) }

    static func samplePeak(_ x: [Float]) -> Double {
        db(Double(x.reduce(0) { max($0, abs($1)) }))
    }

    static let factor = 4
    static let taps = 49

    /// 多相系数：phases[p][k] 乘 x[n - k]，得到第 n 个样本之后第 p 个过采样点。
    static let phases: [[Double]] = {
        let c = (0..<taps).map { j -> Double in
            let m = Double(j - (taps - 1) / 2)
            let sinc = m == 0 ? 1 : sin(.pi * m / Double(factor)) / (.pi * m / Double(factor))
            return sinc * 0.5 * (1 - cos(2 * .pi * Double(j) / Double(taps - 1)))
        }
        return (0..<factor).map { p in stride(from: p, to: taps, by: factor).map { c[$0] } }
    }()

    static func truePeak(_ x: [Float]) -> Double {
        var peak = 0.0
        x.withUnsafeBufferPointer { buf in
            for n in 0..<buf.count {
                for coefs in phases {
                    var acc = 0.0
                    for (k, c) in coefs.enumerated() where n - k >= 0 { acc += Double(buf[n - k]) * c }
                    peak = max(peak, abs(acc))
                }
            }
        }
        return db(max(peak, Double(x.reduce(0) { max($0, abs($1)) })))
    }

    /// 用 AVAssetReader 把 M4B / M4A 解码成单声道 f32。
    static func decode(_ url: URL) async throws -> [Float] {
        let asset = AVURLAsset(url: url)
        let tracks = try await asset.loadTracks(withMediaType: .audio)
        let track = try XCTUnwrap(tracks.first)
        let reader = try AVAssetReader(asset: asset)
        let output = AVAssetReaderTrackOutput(track: track, outputSettings: [
            AVFormatIDKey: kAudioFormatLinearPCM, AVLinearPCMBitDepthKey: 32, AVLinearPCMIsFloatKey: true,
            AVLinearPCMIsNonInterleaved: false, AVLinearPCMIsBigEndianKey: false,
        ])
        reader.add(output)
        XCTAssertTrue(reader.startReading())
        var out: [Float] = []
        while let buffer = output.copyNextSampleBuffer() {
            guard let block = CMSampleBufferGetDataBuffer(buffer) else { continue }
            let length = CMBlockBufferGetDataLength(block)
            var chunk = [Float](repeating: 0, count: length / 4)
            chunk.withUnsafeMutableBytes { raw in
                _ = CMBlockBufferCopyDataBytes(block, atOffset: 0, dataLength: length, destination: raw.baseAddress!)
            }
            out.append(contentsOf: chunk)
        }
        XCTAssertEqual(reader.status, .completed, "解码：\(String(describing: reader.error))")
        return out
    }
}

@MainActor
final class ExportCodecPeakTests: XCTestCase {
    private var tmp: TempDir!
    private var controller: RenderController?

    override func setUp() async throws { tmp = try TempDir("aw-codec-peak") }

    override func tearDown() async throws {
        await controller?.shutdown()
        controller = nil
        tmp = nil
    }

    private func renderedStore() async throws -> ProjectStore {
        let store = try await ProjectStore.open(url: try await tmp.createProject(TestBooks.big(chapters: 2, sentences: 6)))
        let c = RenderController(store: store, engine: PeakyEngine(),
                                 profile: RenderProfile(modelID: .qwen3CustomVoice0_6B, lanes: 2))
        controller = c
        _ = await c.start()
        await c.enqueueBook()
        try await waitUntil("全书合成完", timeout: 60) {
            Task { await store.refreshAllStatuses() }
            return store.bookStatus.map { $0.ready == $0.total && $0.total > 0 } ?? false
        }
        return store
    }

    /// AudioToolbox 的 AAC-LC 在 24 kHz 单声道下能不能开这个码率。
    private static func encoderAccepts(_ kbps: UInt32) -> Bool {
        (try? AacEncoder(sampleRate: Double(PeakyEngine.sampleRate), channels: 1, bitrateKbps: Int(kbps))) != nil
    }

    func testEncodedPeaksStayWithinPresetLimits() async throws {
        let store = try await renderedStore()
        let project = store.project
        var failures: [String] = []
        for (preset, limit) in [(LoudnessPreset.podcast, -1.0), (.acx, -3.0)] {
            var settings = try project.exportSettings()
            settings.loudness = preset
            _ = try project.saveExportSettings(settings: settings)
            for kbps in ExportController.bitrates {
                guard Self.encoderAccepts(kbps) else {
                    print("F-METRIC \(preset) \(kbps) kbps：24 kHz 单声道编码器不支持这个码率，跳过")
                    continue
                }
                let dir = tmp.url.appendingPathComponent("\(preset)-\(kbps)", isDirectory: true)
                try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
                let encoder = RecordingEncoder()
                let files = try await exportBookCancellable(
                    project: project,
                    options: ExportOptions(split: .wholeBook, volumeIds: nil, outDir: dir.path, bitrateKbps: kbps, srt: false),
                    encoder: encoder, listener: SilentExportListener())
                let pre = encoder.pcm
                let post = try await PeakMeter.decode(URL(fileURLWithPath: try XCTUnwrap(files.first).path))
                let (preSP, preTP) = (PeakMeter.samplePeak(pre), PeakMeter.truePeak(pre))
                let (postSP, postTP) = (PeakMeter.samplePeak(post), PeakMeter.truePeak(post))
                print(String(format: "F-METRIC %@ %3d kbps：编码前 采样 %.2f dBFS / 真峰 %.2f dBTP；编码后 采样 %.2f dBFS / 真峰 %.2f dBTP",
                             "\(preset)", kbps, preSP, preTP, postSP, postTP))
                let measured = preset == .podcast ? postTP : postSP
                if measured > limit { failures.append("\(preset) \(kbps) kbps 编码后 \(measured) > \(limit)") }
            }
        }
        XCTAssertTrue(failures.isEmpty, failures.joined(separator: "；"))
    }
}
