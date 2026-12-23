// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AVFoundation
import AWCore
import Foundation
import Observation

/// 试听声音：用当前引擎合成一句示例，在内存里包成 WAV 交给 AVAudioPlayer 播放。
/// 同一时间只播一个；再点同一个按钮就停。
@Observable
@MainActor
final class VoicePreview: NSObject, AVAudioPlayerDelegate {
    /// 正在合成或播放的声音 id，驱动试听按钮状态。
    private(set) var playingID: String?
    private(set) var loadingID: String?
    var errorText: String?

    @ObservationIgnored private let makeEngine: @Sendable () -> any TtsEngine
    @ObservationIgnored private var player: AVAudioPlayer?
    @ObservationIgnored private var pending: [TtsAudio] = []
    @ObservationIgnored private var assembling = false
    @ObservationIgnored private var task: Task<Void, Never>?
    /// 不能试听的原因（选角进行中，合成保持暂停）；nil = 可以。
    @ObservationIgnored var blockedReason: (@MainActor () -> String?)?

    init(makeEngine: @escaping @Sendable () -> any TtsEngine) {
        self.makeEngine = makeEngine
    }

    /// 试听：text 为 nil 时用示例句；key 区分同一声音的不同按钮（例如角色试听），默认用声音 id。
    /// 试听文字上限（字）：整段送去合成太慢，也不必要。
    static let auditionLimit = 220

    static func auditionText(_ text: String) -> String { String(text.prefix(auditionLimit)) }

    func toggle(voiceID: String, language: String, text: String? = nil, key: String? = nil) {
        let id = key ?? voiceID
        if playingID == id || loadingID == id {
            stop()
            return
        }
        stop()
        if let reason = blockedReason?() {
            errorText = reason
            return
        }
        loadingID = id
        errorText = nil
        let engine = makeEngine()
        let request = TtsRequest(text: text ?? VoiceCatalog.sampleText(language: language), voiceId: voiceID,
                                 language: language, seed: 1)
        task = Task {
            do {
                let audio = try await engine.synthesize(req: request)
                try Task.checkCancellation()
                play(audio, voiceID: id)
            } catch is CancellationError {
            } catch {
                guard !Task.isCancelled else { return }
                loadingID = nil
                errorText = "试听失败：\(CoreErrorText.message(error))"
            }
        }
    }

    /// 整段试听仅接受本机音色。音频只留在内存里，按实际帧数限制长度。
    func audition(_ lines: [TtsRequest], key: String, started: @escaping @MainActor () -> Void) {
        if playingID == key || loadingID == key { stop(); return }
        stop()
        if let reason = blockedReason?() { errorText = reason; return }
        guard !lines.isEmpty, lines.allSatisfy({ req in VoiceCatalog.all.contains { $0.id == req.voiceId } })
        else { errorText = "未找到可以本机试听的句子。"; return }
        loadingID = key
        errorText = nil
        let engine = makeEngine()
        assembling = true
        task = Task {
            defer {
                if !Task.isCancelled {
                    assembling = false
                    if player == nil { loadingID = nil }
                }
            }
            do {
                var duration = 0.0
                for req in lines {
                    try Task.checkCancellation()
                    var audio = try await engine.synthesize(req: req)
                    try Task.checkCancellation()
                    guard audio.sampleRate > 0, !audio.pcmF32le.isEmpty, audio.pcmF32le.count % 4 == 0 else {
                        stop()
                        errorText = "声音格式不正确，无法试听。"
                        return
                    }
                    let rate = Double(audio.sampleRate)
                    let room = Int((30 - duration) * rate)
                    let frames = audio.pcmF32le.count / 4
                    if frames > room && duration >= 15 { break }
                    if frames > room { audio.pcmF32le = audio.pcmF32le.prefix(room * 4) }
                    // 首句生成后立即播放。后续句先放队列，前一句已播完则直接续播。
                    if player == nil {
                        play(audio, voiceID: key)
                        guard playingID == key else { stop(); return }
                        if duration == 0 { started() }
                    } else {
                        pending.append(audio)
                    }
                    duration += Double(min(frames, room)) / rate
                    if frames >= room { break }
                }
            } catch is CancellationError {
            } catch {
                guard !Task.isCancelled else { return }
                stop()
                errorText = "试听失败：\(CoreErrorText.message(error))"
            }
        }
    }

    func stop() {
        task?.cancel()
        task = nil
        assembling = false
        pending.removeAll()
        player?.stop()
        player = nil
        playingID = nil
        loadingID = nil
    }

    func listen(_ pcm: Data, key: String) {
        let wasPlaying = playingID == key
        stop()
        guard !wasPlaying else { return }
        errorText = nil
        play(TtsAudio(sampleRate: 24_000, modelId: "试听", pcmF32le: pcm), voiceID: key)
    }

    private func play(_ audio: TtsAudio, voiceID: String) {
        loadingID = nil
        do {
            let next = try AVAudioPlayer(data: WAV.float32(audio.pcmF32le, sampleRate: audio.sampleRate))
            next.delegate = self
            guard next.play() else { errorText = "试听失败：播放设备不可用"; return }
            player = next
            playingID = voiceID
        } catch {
            errorText = "试听失败：音频无法播放"
        }
    }

    nonisolated func audioPlayerDidFinishPlaying(_ player: AVAudioPlayer, successfully flag: Bool) {
        let id = ObjectIdentifier(player)
        Task { @MainActor in
            guard let current = self.player, ObjectIdentifier(current) == id else { return }
            self.player = nil
            guard flag, let key = self.playingID else {
                self.stop()
                self.errorText = "试听中断，请重试。"
                return
            }
            self.playingID = nil
            if !self.pending.isEmpty {
                self.play(self.pending.removeFirst(), voiceID: key)
                if self.playingID == nil { self.stop() }
            } else if self.assembling {
                self.loadingID = key
            }
        }
    }
}

/// 把小端 Float32 单声道 PCM 包成 WAV（IEEE float，格式码 3）。
enum WAV {
    static func float32(_ pcm: Data, sampleRate: UInt32) -> Data {
        var data = Data()
        func put<T: FixedWidthInteger>(_ value: T) { withUnsafeBytes(of: value.littleEndian) { data.append(contentsOf: $0) } }
        data.append(contentsOf: Array("RIFF".utf8)); put(UInt32(36 + pcm.count))
        data.append(contentsOf: Array("WAVEfmt ".utf8)); put(UInt32(16))
        put(UInt16(3)); put(UInt16(1)); put(sampleRate); put(sampleRate * 4); put(UInt16(4)); put(UInt16(32))
        data.append(contentsOf: Array("data".utf8)); put(UInt32(pcm.count))
        data.append(pcm)
        return data
    }
}
