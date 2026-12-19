// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AVFoundation
import Foundation

/// f32 小端单声道 PCM → AVAudioPCMBuffer。
enum PCM {
    /// 空数据或格式建不出来时返回 nil。
    static func buffer(f32le data: Data, sampleRate: Double) -> AVAudioPCMBuffer? {
        let frames = data.count / MemoryLayout<Float>.size
        guard frames > 0, let format = format(sampleRate: sampleRate),
              let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(frames)),
              let channel = buffer.floatChannelData?[0] else { return nil }
        // Data 可能不按 4 字节对齐，按字节拷
        data.withUnsafeBytes { raw in
            _ = memcpy(channel, raw.baseAddress!, frames * MemoryLayout<Float>.size)
        }
        buffer.frameLength = AVAudioFrameCount(frames)
        return buffer
    }

    static func format(sampleRate: Double) -> AVAudioFormat? {
        AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: sampleRate, channels: 1, interleaved: false)
    }
}

enum AudioOutputError: Error {
    case format
}

/// 播放输出：AVAudioPlayerNode → AVAudioUnitTimePitch（倍速，不变调）→ 主混音。
/// `offline: true` 时走手动渲染模式（测试里用 `renderOffline` 推进时间，不出声）。
/// `playedFrames` 是播放节点已经消耗的源样本数，`reset()` 后归零；暂停时保持。
@MainActor
final class AudioOutput {
    private let engine = AVAudioEngine()
    private let player = AVAudioPlayerNode()
    private let pitch = AVAudioUnitTimePitch()
    private let offline: Bool
    private var offlineBuffer: AVAudioPCMBuffer?
    private(set) var sampleRate: Double = 24_000
    private var lastPlayed: Int64 = 0
    private var observer: NSObjectProtocol?
    /// 音频设备或格式变了（拔耳机、换输出设备）：系统已停掉引擎，已排的块作废。
    var onConfigurationChange: (@MainActor () -> Void)?

    var rate: Float {
        get { pitch.rate }
        set {
            pitch.rate = newValue
            // 1.0× 时旁路：时间伸缩会预读约 80 ms，旁路后位置与出声一致
            pitch.bypass = newValue == 1
        }
    }

    init(offline: Bool = false) throws {
        self.offline = offline
        engine.attach(player)
        engine.attach(pitch)
        try connect(sampleRate: sampleRate)
        pitch.bypass = true
        if offline {
            guard let format = PCM.format(sampleRate: sampleRate) else { throw AudioOutputError.format }
            try engine.enableManualRenderingMode(.offline, format: format, maximumFrameCount: 8_192)
            engine.connect(engine.mainMixerNode, to: engine.outputNode, format: format)
            offlineBuffer = AVAudioPCMBuffer(pcmFormat: engine.manualRenderingFormat, frameCapacity: 8_192)
        }
        engine.prepare()
        guard !offline else { return }
        observer = NotificationCenter.default.addObserver(
            forName: .AVAudioEngineConfigurationChange, object: engine, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.onConfigurationChange?() }
        }
    }

    var isPlaying: Bool { player.isPlaying }

    /// 块的采样率和当前连接不同时（M1 都是 24 kHz）重新连接；会清掉已排的块。
    func prepare(sampleRate rate: Double) throws {
        guard rate != sampleRate else { return }
        reset()
        let wasRunning = engine.isRunning
        engine.stop()
        try connect(sampleRate: rate)
        if wasRunning { try engine.start() }
    }

    func schedule(_ buffer: AVAudioPCMBuffer) {
        player.scheduleBuffer(buffer, completionHandler: nil)
    }

    func play() throws {
        if !engine.isRunning { try engine.start() }
        player.play()
    }

    func pause() {
        _ = playedFrames
        player.pause()
    }

    /// 停下并清掉所有已排的块，已播样本数归零。
    func reset() {
        player.stop()
        lastPlayed = 0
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
            lastPlayed = max(0, time.sampleTime)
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

    private func connect(sampleRate rate: Double) throws {
        guard let format = PCM.format(sampleRate: rate) else { throw AudioOutputError.format }
        engine.disconnectNodeOutput(player)
        engine.disconnectNodeOutput(pitch)
        engine.connect(player, to: pitch, format: format)
        engine.connect(pitch, to: engine.mainMixerNode, format: format)
        sampleRate = rate
    }
}
