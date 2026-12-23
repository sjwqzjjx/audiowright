// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import CryptoKit
import Foundation

/// 以下波形均由本项目从零合成，不引用录音或现成曲谱。合成出的音频按 CC0 1.0 提供。
enum SoundPreset: String, CaseIterable {
    case rain, door, steps, knock, suspense

    var id: String { "cc0-v1-" + rawValue }

    static func isBuiltin(_ id: String) -> Bool { allCases.contains { $0.id == id } }

    private var specification: (String, String, Double, [String]) {
        switch self {
        case .rain: ("客栈檐雨", "ambience", 6, ["雨", "雨声", "下雨", "客栈", "rain"])
        case .door: ("木门轻启", "sfx", 1.35, ["开门", "推门", "进门", "door"])
        case .steps: ("木地板脚步", "sfx", 2, ["脚步", "行走", "steps"])
        case .knock: ("两声叩门", "sfx", 0.9, ["敲门", "叩门", "knock"])
        case .suspense: ("暗流", "music", 8, ["紧张", "悬疑", "转折", "suspense"])
        }
    }

    var kind: String { specification.1 }
    var frames: Int64 { Int64(specification.2 * 48000) }

    func create(in directory: URL, expected: String? = nil) throws -> SoundAsset {
        let (name, kind, seconds, tags) = specification
        let frames = Int(seconds * 48000)
        let tau = Double.pi * 2
        var state: UInt64 = 196_903
        var low = [0.0, 0.0]
        var pcm = [Float](repeating: 0, count: frames * 2)
        for frame in 0..<frames {
            if frame % 8192 == 0 { try Task.checkCancellation() }
            let t = Double(frame) / 48000
            let fade = min(1, t * 120, (seconds - t) * 120)
            for ch in 0...1 {
                state = state &* 6364136223846793005 &+ 1
                let noise = Double(Int32(truncatingIfNeeded: state >> 32)) / 2147483648.0
                low[ch] += 0.17 * (noise - low[ch])
                let side = Double(ch)
                let value: Double
                switch self {
                case .rain:
                    let drop = t.truncatingRemainder(dividingBy: 0.37 + 0.09 * side)
                    let bed = 0.32 * low[ch] + 0.035 * noise
                    value = bed + 0.1 * exp(-95 * drop) * sin(tau * (920 + side * 190 + drop * 4000) * drop)
                case .door:
                    let latch = exp(-60 * t) * (noise * 0.18 + 0.32 * sin(tau * 370 * t))
                    let rub = sin(tau * (161 * t + 70 * t * t + 0.55 * sin(24 * t)))
                    value = latch + sin(.pi * t / seconds) * (0.16 * rub + 0.09 * low[ch]) * (1 - side * 0.22)
                case .steps:
                    let step = t.truncatingRemainder(dividingBy: 0.5)
                    let pan = Int(t * 2) % 2 == ch ? 1.0 : 0.63
                    let heel = 0.48 * sin(tau * 98 * step) + 0.26 * low[ch]
                    value = pan * (exp(-29 * step) * heel + exp(-50 * abs(step - 0.13)) * 0.32 * low[ch])
                case .knock:
                    let hit = t < 0.27 ? t : t - 0.27
                    let wood = 0.52 * sin(tau * 197 * hit) + 0.19 * sin(tau * 423 * hit)
                    value = exp(-27 * hit) * (wood + 0.23 * low[ch]) * (1 - side * 0.13)
                case .suspense:
                    let note = [110.0, 165, 220, 233, 165, 110, 147, 116][Int(t)]
                    let beat = t - floor(t)
                    let pluck = sin(tau * note * beat) * exp(-3 * beat) * min(1, beat * 65)
                    let pad = sin(tau * 55 * t) + 0.53 * sin(tau * (82 + side) * t)
                    value = 0.19 * pluck + 0.095 * pad * pow(sin(.pi * t / seconds), 2)
                }
                pcm[frame * 2 + ch] = Float(value * fade)
            }
        }
        let data = pcm.withUnsafeBytes { Data($0) }
        let fingerprint = SoundFiles.hex(SHA256.hash(data: data))
        if let expected, expected != fingerprint { throw SoundError.mismatch }
        // 内容相同就不重写：混音可能正开着这个文件。
        let url = directory.appendingPathComponent(fingerprint + ".f32")
        if (try? SoundFiles.digest(url, bytes: Int64(data.count))) != fingerprint {
            try data.write(to: url, options: .atomic)
        }
        return SoundAsset(id: id, name: name, kind: kind, frames: Int64(frames), fingerprint: fingerprint,
                          tags: tags, originalRate: 48000, originalChannels: 2, source: "声剧坊原创合成",
                          license: "CC0 1.0", shareable: true,
                          generation: SoundGeneration(prompt: name, modelVersion: "声剧坊合成器 1",
                                                      parameters: ["音型": rawValue], seed: 196_903))
    }
}
