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
    @ObservationIgnored private var task: Task<Void, Never>?
    /// 不能试听的原因（选角进行中：LLM 与 TTS 不同时驻留）；nil = 可以。
    @ObservationIgnored var blockedReason: (@MainActor () -> String?)?

    init(makeEngine: @escaping @Sendable () -> any TtsEngine) {
        self.makeEngine = makeEngine
    }

    /// 试听：text 为 nil 时用示例句；key 区分同一声音的不同按钮（例如角色试听），默认用声音 id。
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
                loadingID = nil
                errorText = "试听失败：\(CoreErrorText.message(error))"
            }
        }
    }

    func stop() {
        task?.cancel()
        task = nil
        player?.stop()
        player = nil
        playingID = nil
        loadingID = nil
    }

    private func play(_ audio: TtsAudio, voiceID: String) {
        loadingID = nil
        do {
            let next = try AVAudioPlayer(data: WAV.float32(audio.pcmF32le, sampleRate: audio.sampleRate))
            next.delegate = self
            next.play()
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
            self.playingID = nil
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
