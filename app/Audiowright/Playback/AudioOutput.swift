// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AVFoundation
import Foundation

/// 输入为小端 Float32，双声道按左右交错；播放节点使用分离的声道平面。
enum PCM {
    static func buffer(f32le data: Data, sampleRate: Double, channels: UInt32 = 1) -> AVAudioPCMBuffer? {
        guard !data.isEmpty, let format = format(sampleRate: sampleRate, channels: channels) else { return nil }
        let stride = MemoryLayout<Float>.size * Int(channels)
        guard data.count.isMultiple(of: stride),
              let frames = AVAudioFrameCount(exactly: data.count / stride),
              let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: frames),
              let planes = buffer.floatChannelData else { return nil }
        // Data 切片可能不对齐。单声道保持直接拷贝，立体声按帧拆开，绝不把样本数当作帧数。
        data.withUnsafeBytes { raw in
            if channels == 1 {
                _ = memcpy(planes[0], raw.baseAddress!, raw.count)
            } else {
                for frame in 0..<Int(frames) {
                    let offset = frame * stride
                    planes[0][frame] = raw.loadUnaligned(fromByteOffset: offset, as: Float.self)
                    planes[1][frame] = raw.loadUnaligned(fromByteOffset: offset + 4, as: Float.self)
                }
            }
        }
        buffer.frameLength = frames
        return buffer
    }

    static func format(sampleRate: Double, channels: UInt32 = 1) -> AVAudioFormat? {
        guard sampleRate.isFinite, sampleRate > 0, channels == 1 || channels == 2 else { return nil }
        return AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: sampleRate,
                             channels: channels, interleaved: false)
    }
}

enum AudioOutputError: Error {
    case format
}

/// 原速时播放节点直连主混音，倍速时才经过 AVAudioUnitTimePitch。
/// `offline: true` 时走手动渲染模式（测试里用 `renderOffline` 推进时间，不出声）。
/// `playedFrames` 是播放节点已经消耗的源帧数，`reset()` 后归零；暂停时保持。
@MainActor
final class AudioOutput {
    private let engine = AVAudioEngine()
    private let player = AVAudioPlayerNode()
    private let pitch = AVAudioUnitTimePitch()
    private let offline: Bool
    private(set) var offlineBuffer: AVAudioPCMBuffer?
    private(set) var sampleRate: Double = 24_000
    private(set) var channels: UInt32 = 1
    private var lastPlayed: Int64 = 0
    private var baseFrame: Int64 = 0
    private var queued: [(start: Int64, buffer: AVAudioPCMBuffer)] = []
    private var observer: NSObjectProtocol?
    /// 音频设备或格式变了（拔耳机、换输出设备）：系统已停掉引擎，已排的块作废。
    var onConfigurationChange: (@MainActor () -> Void)?

    var rate: Float {
        get { pitch.rate }
        set {
            guard (pitch.rate == 1) != (newValue == 1) else {
                pitch.rate = newValue
                return
            }
            // 换接音频节点会清空播放队列。只重排尚未播放的部分，源时钟保持连续。
            let playing = player.isPlaying
            let frame = playedFrames
            let format = player.outputFormat(forBus: 0)
            player.stop()
            pitch.reset()
            pitch.rate = newValue
            route(format)
            baseFrame = frame
            for item in queued {
                let skip = max(0, frame - item.start)
                if skip < item.buffer.frameLength, let buffer = Self.suffix(item.buffer, skipping: Int(skip)) {
                    player.scheduleBuffer(buffer, completionHandler: nil)
                }
            }
            if playing { player.play() }
        }
    }

    init(offline: Bool = false) throws {
        self.offline = offline
        engine.attach(player)
        engine.attach(pitch)
        try connect(sampleRate: sampleRate, channels: channels)
        engine.prepare()
        guard !offline else { return }
        observer = NotificationCenter.default.addObserver(
            forName: .AVAudioEngineConfigurationChange, object: engine, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.onConfigurationChange?() }
        }
    }

    var isPlaying: Bool { player.isPlaying }

    /// 格式切换会清掉已排的块，调用者需先等旧格式播放结束。
    func prepare(sampleRate rate: Double, channels: UInt32 = 1) throws {
        guard rate != sampleRate || channels != self.channels else { return }
        reset()
        let wasRunning = engine.isRunning
        engine.stop()
        if offline { engine.disableManualRenderingMode() }
        try connect(sampleRate: rate, channels: channels)
        engine.prepare()
        if wasRunning { try engine.start() }
    }

    func schedule(_ buffer: AVAudioPCMBuffer) {
        let start = queued.last.map { $0.start + Int64($0.buffer.frameLength) } ?? 0
        let played = playedFrames
        queued.removeAll { $0.start + Int64($0.buffer.frameLength) <= played }
        queued.append((start, buffer))
        player.scheduleBuffer(buffer, completionHandler: nil)
    }

    private static func suffix(_ buffer: AVAudioPCMBuffer, skipping n: Int) -> AVAudioPCMBuffer? {
        if n == 0 { return buffer }
        let count = buffer.frameLength - AVAudioFrameCount(n)
        guard let copy = AVAudioPCMBuffer(pcmFormat: buffer.format, frameCapacity: count),
              let src = buffer.floatChannelData, let dst = copy.floatChannelData else { return nil }
        for ch in 0..<Int(buffer.format.channelCount) {
            memcpy(dst[ch], src[ch] + n, Int(count) * MemoryLayout<Float>.size)
        }
        copy.frameLength = count
        return copy
    }

    func play() throws {
        if !engine.isRunning { try engine.start() }
        player.play()
    }

    func pause() {
        _ = playedFrames
        player.pause()
    }

    /// 停下并清掉所有已排的块，已播帧数归零。
    func reset() {
        player.stop()
        pitch.reset()
        lastPlayed = 0
        baseFrame = 0
        queued.removeAll()
    }

    /// 停掉引擎（关闭项目时）。
    func shutdown() {
        reset()
        engine.stop()
        if let observer { NotificationCenter.default.removeObserver(observer) }
        observer = nil
    }

    var playedFrames: Int64 {
        if player.isPlaying, let node = player.lastRenderTime, node.isSampleTimeValid,
           let time = player.playerTime(forNodeTime: node) {
            lastPlayed = baseFrame + max(0, time.sampleTime)
        }
        return lastPlayed
    }

    /// 离线模式下推进 frames 帧（输出采样率），返回实际渲染的帧数。
    @discardableResult
    func renderOffline(frames: AVAudioFrameCount) throws -> AVAudioFrameCount {
        guard offline, let buffer = offlineBuffer else { return 0 }
        if !engine.isRunning { try engine.start() }
        let count = min(frames, buffer.frameCapacity)
        _ = try engine.renderOffline(count, to: buffer)
        return buffer.frameLength
    }

    // 即使 bypass，时间伸缩单元也会预读约 80 ms，导致暂停和换流后仍有旧音频。
    private func route(_ format: AVAudioFormat) {
        engine.disconnectNodeOutput(player)
        engine.disconnectNodeOutput(pitch)
        if rate == 1 {
            engine.connect(player, to: engine.mainMixerNode, format: format)
        } else {
            engine.connect(player, to: pitch, format: format)
            engine.connect(pitch, to: engine.mainMixerNode, format: format)
        }
    }

    private func connect(sampleRate rate: Double, channels: UInt32) throws {
        guard let format = PCM.format(sampleRate: rate, channels: channels) else { throw AudioOutputError.format }
        route(format)
        if offline {
            try engine.enableManualRenderingMode(.offline, format: format, maximumFrameCount: 8_192)
            engine.connect(engine.mainMixerNode, to: engine.outputNode, format: format)
            offlineBuffer = AVAudioPCMBuffer(pcmFormat: engine.manualRenderingFormat, frameCapacity: 8_192)
        }
        sampleRate = rate
        self.channels = channels
    }
}
