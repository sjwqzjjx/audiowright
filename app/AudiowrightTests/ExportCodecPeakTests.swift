// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// 编码后的峰值（M2 段 F 审查 I2、复审 I2）：用真 AudioToolbox AAC 编码导出（24 / 44.1 / 48 kHz × 单声道 / 立体声，
// 码率取界面在该格式下给 ACX / 播客开放的全部码率），再用 AVFoundation 解码回 PCM，
// 测编码前后的采样峰值和真峰值（BS.1770 的 4 倍过采样口径）。播客编码后须 ≤ -1 dBTP，ACX 编码后须 ≤ -3 dBFS。
// AAC 前导由编辑列表与预滚分组共同描述，解码后的有效帧数只允许毫秒取整误差。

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

    /// 交错 PCM 的第 `channel` 个声道。
    static func channel(_ x: [Float], _ channel: Int, of channels: Int) -> [Float] {
        stride(from: channel, to: x.count, by: channels).map { x[$0] }
    }

    /// 用 AVAssetReader 把 M4B / M4A 解码成交错 f32，连同声道数和采样率。
    static func decode(_ url: URL) async throws -> (pcm: [Float], channels: Int, rate: Double) {
        let asset = AVURLAsset(url: url)
        let tracks = try await asset.loadTracks(withMediaType: .audio)
        let track = try XCTUnwrap(tracks.first)
        let descs = try await track.load(.formatDescriptions)
        let desc = try XCTUnwrap(descs.first)
        let asbd = try XCTUnwrap(CMAudioFormatDescriptionGetStreamBasicDescription(desc)).pointee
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
        return (out, Int(asbd.mChannelsPerFrame), asbd.mSampleRate)
    }
}

/// BS.1770-4 积分响度（LUFS）：K 加权（滤波器按 libebur128 的公式对任意采样率设计），400 ms 块、
/// 75% 重叠，-70 LUFS 绝对门限 + 相对 -10 LU 门限；各声道功率相加（声道权重 1）。
enum Loudness {
    private static func biquads(_ rate: Double) -> [(b: [Double], a: [Double])] {
        var k = tan(.pi * 1681.974450955533 / rate)
        let vh = pow(10, 3.999843853973347 / 20), vb = pow(vh, 0.4996667741545416)
        var q = 0.7071752369554196
        var a0 = 1 + k / q + k * k
        let shelf = (b: [(vh + vb * k / q + k * k) / a0, 2 * (k * k - vh) / a0, (vh - vb * k / q + k * k) / a0],
                     a: [1, 2 * (k * k - 1) / a0, (1 - k / q + k * k) / a0])
        k = tan(.pi * 38.13547087602444 / rate)
        q = 0.5003270373238773
        a0 = 1 + k / q + k * k
        let highpass = (b: [1.0, -2, 1], a: [1, 2 * (k * k - 1) / a0, (1 - k / q + k * k) / a0])
        return [shelf, highpass]
    }

    static func integrated(_ pcm: [Float], channels: Int, rate: Double) -> Double {
        let filters = biquads(rate)
        let frames = pcm.count / channels
        var weighted = [[Double]](repeating: [], count: channels)
        for c in 0..<channels {
            var x = PeakMeter.channel(pcm, c, of: channels).map(Double.init)
            for f in filters {
                var (x1, x2, y1, y2) = (0.0, 0.0, 0.0, 0.0)
                for n in x.indices {
                    let y = f.b[0] * x[n] + f.b[1] * x1 + f.b[2] * x2 - f.a[1] * y1 - f.a[2] * y2
                    (x2, x1, y2, y1) = (x1, x[n], y1, y)
                    x[n] = y
                }
            }
            weighted[c] = x
        }
        let block = Int(0.4 * rate), hop = block / 4
        var powers: [Double] = []
        var start = 0
        while start + block <= frames {
            powers.append((0..<channels).reduce(0) { sum, c in
                sum + weighted[c][start..<start + block].reduce(0) { $0 + $1 * $1 } / Double(block)
            })
            start += hop
        }
        let lufs = { (p: Double) in -0.691 + 10 * log10(p) }
        let absolute = powers.filter { lufs($0) > -70 }
        guard !absolute.isEmpty else { return -.infinity }
        let relative = lufs(absolute.reduce(0, +) / Double(absolute.count)) - 10
        let gated = absolute.filter { lufs($0) > relative }
        return lufs(gated.reduce(0, +) / Double(gated.count))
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

    /// 复审 I2：六种格式组合 × ACX / 播客开放的每个码率，编码后都达标；
    /// 顺带测标准预设在每种组合最低码率下的编码后峰值（复审 M2，标准没有编码余量，只要求不削波）。
    func testEncodedPeaksStayWithinPresetLimits() async throws {
        let store = try await renderedStore()
        let project = store.project
        var failures: [String] = []
        let formats: [(ExportSampleRate, ExportChannels)] = [
            (.hz24000, .mono), (.hz24000, .stereo), (.hz44100, .mono),
            (.hz44100, .stereo), (.hz48000, .mono), (.hz48000, .stereo),
        ]
        for (rate, channels) in formats {
            for (preset, limit) in [(LoudnessPreset.podcast, -1.0), (.acx, -3.0)] {
                for kbps in ExportController.bitrates(sampleRate: rate, channels: channels, loudness: preset) {
                    let result = try await exportAndMeasure(project, preset: preset, rate: rate, channels: channels, kbps: kbps)
                    let measured = preset == .podcast ? result.postTP : result.postSP
                    if measured > limit {
                        failures.append("\(preset) \(rate.title)\(channels.title) \(kbps) kbps 编码后 \(measured) > \(limit)")
                    }
                }
            }
            let lowest = try XCTUnwrap(ExportController.bitrates(sampleRate: rate, channels: channels).first)
            let standard = try await exportAndMeasure(project, preset: .standard, rate: rate, channels: channels, kbps: lowest)
            if standard.postTP > Self.standardTruePeakLimit {
                failures.append("standard \(rate.title)\(channels.title) \(lowest) kbps 编码后真峰值 \(standard.postTP)")
            }
        }
        XCTAssertTrue(failures.isEmpty, failures.joined(separator: "；"))
    }

    /// 标准预设编码后的真峰值上限：不削波且留 0.5 dB（标准限的是编码前 -3 dBFS，不给编码留余量，保持与 M1 逐位相同）。
    static let standardTruePeakLimit = -0.5

    private struct Measured { var postSP: Double; var postTP: Double }

    private func exportAndMeasure(_ project: Project, preset: LoudnessPreset, rate: ExportSampleRate,
                                  channels: ExportChannels, kbps: UInt32) async throws -> Measured {
        var settings = try project.exportSettings()
        settings.loudness = preset
        settings.sampleRate = rate
        settings.channels = channels
        settings.bitrateKbps = kbps
        _ = try project.saveExportSettings(settings: settings)
        let dir = tmp.url.appendingPathComponent("\(preset)-\(rate.hz)-\(channels.count)-\(kbps)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let encoder = RecordingEncoder()
        let files = try await exportBookCancellable(
            project: project,
            options: ExportOptions(split: .wholeBook, volumeIds: nil, outDir: dir.path, bitrateKbps: kbps, srt: false),
            encoder: encoder, listener: SilentExportListener())
        let ch = Int(channels.count)
        let pre = PeakMeter.channel(encoder.pcm, 0, of: ch)
        let decoded = try await PeakMeter.decode(URL(fileURLWithPath: try XCTUnwrap(files.first).path))
        XCTAssertEqual(Double(decoded.pcm.count / ch), Double(encoder.pcm.count / ch),
                       accuracy: decoded.rate / 2000 + 1, "解码后不能重复裁掉 AAC 前导")
        XCTAssertEqual(decoded.channels, ch)
        XCTAssertEqual(decoded.rate, Double(rate.hz))
        let posts = (0..<decoded.channels).map { PeakMeter.channel(decoded.pcm, $0, of: decoded.channels) }
        let postSP = posts.map(PeakMeter.samplePeak).max() ?? -.infinity
        let postTP = posts.map(PeakMeter.truePeak).max() ?? -.infinity
        let preLufs = Loudness.integrated(encoder.pcm, channels: ch, rate: Double(rate.hz))
        let postLufs = Loudness.integrated(decoded.pcm, channels: decoded.channels, rate: decoded.rate)
        print(String(format: "F-METRIC %@ %@%@ %3d kbps：编码前 采样 %.2f dBFS / 真峰 %.2f dBTP / %.2f LUFS；"
                     + "编码后 采样 %.2f dBFS / 真峰 %.2f dBTP / %.2f LUFS",
                     "\(preset)", rate.title, channels.title, kbps, PeakMeter.samplePeak(pre), PeakMeter.truePeak(pre),
                     preLufs, postSP, postTP, postLufs))
        return Measured(postSP: postSP, postTP: postTP)
    }
}
