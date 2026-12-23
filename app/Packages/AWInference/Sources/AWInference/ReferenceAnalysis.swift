// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import AWInferenceProtocol

/// 所有区间均为 48 kHz 单声道帧。检测器缺失时才退回短时能量门限。
public struct ReferenceAnalysis: Sendable {
    public let range: Range<Int>
    public let noisy: Bool
    public let remarks: [String]

    public static func select(_ pcm: [Float], speech: [Range<Int>]? = nil) throws -> Self {
        let rate = 48_000, hop = 960
        guard pcm.count >= 3 * rate, pcm.count <= 120 * rate, pcm.allSatisfy({ $0.isFinite && abs($0) <= 8 }) else {
            throw InferenceError(.invalidRequest, "参考音频需 3–120 秒，建议提供 5–30 秒单人录音。")
        }
        let levels = stride(from: 0, to: pcm.count, by: hop).map { start -> Float in
            let block = pcm[start..<min(start + hop, pcm.count)]
            return sqrt(block.reduce(Float.zero) { $0 + $1 * $1 } / Float(block.count))
        }
        let cutoff = max(0.001, (levels.max() ?? 0) * 0.06)
        var active = levels.map { $0 > cutoff }
        if let speech {
            active = [Bool](repeating: false, count: levels.count)
            for span in speech {
                let lower = max(0, span.lowerBound) / hop
                let upper = (min(pcm.count, max(0, span.upperBound)) + hop - 1) / hop
                if lower < upper {
                    for i in lower..<upper { active[i] = true }
                }
            }
        }
        // 连接短停顿，避开长空白。从长段里按秒滑动，优先 5–15 秒、削波少的片段。
        var runs: [Range<Int>] = []
        for i in active.indices where active[i] {
            if let last = runs.last, i - last.upperBound < 45 {
                runs[runs.count - 1] = last.lowerBound..<(i + 1)
            } else { runs.append(i..<(i + 1)) }
        }
        var best: (score: Double, range: Range<Int>)?
        for run in runs where run.count >= 150 {
            for pos in stride(from: run.lowerBound, through: max(run.lowerBound, run.upperBound - 150), by: 50) {
                let end = min(pos + 750, run.upperBound)
                let window = levels[pos..<end]
                let clipped = window.filter { $0 > 0.95 }.count
                let voiced = active[pos..<end].filter { $0 }.count
                guard voiced >= 75 else { continue }
                let score = Double(min(500, voiced)) - Double(clipped * 4) + Double(voiced) / Double(end - pos)
                if best == nil || score > best!.score {
                    best = (score, max(0, (pos - 6) * hop)..<min(pcm.count, (end + 6) * hop))
                }
            }
        }
        guard let range = best?.range else {
            throw InferenceError(.invalidRequest, "没有找到至少 3 秒的连续人声，请换一段清晰的独白。")
        }
        let segment = pcm[range]
        let rms = sqrt(segment.reduce(Float.zero) { $0 + $1 * $1 } / Float(segment.count))
        guard rms > 0.0001 else { throw InferenceError(.invalidRequest, "录音几乎无声。") }
        let background = levels.indices.filter { !active[$0] }.map { levels[$0] }.sorted()
        let noisy = background.count >= 10 && background[background.count / 2] > max(0.002, rms * 0.08)
        var notes: [String] = []
        if speech == nil { notes.append("未安装 Silero，已按音量截取，请试听确认。") }
        if range.count < rate * 5 { notes.append("样音偏短，建议至少 5 秒。") }
        if rms < 0.02 { notes.append("录音音量偏小，请靠近麦克风。") }
        if segment.filter({ abs($0) >= 0.999 }).count > range.count / 1000 { notes.append("出现削波，建议降低录音增益。") }
        if noisy { notes.append("底噪较明显，建议在安静处录制。") }
        return Self(range: range, noisy: noisy, remarks: notes)
    }

    /// 目标均方根约 -18 dBFS，峰值保留余量，避免放大底噪超过 20 dB。
    public static func normalize(_ pcm: [Float]) throws -> [Float] {
        guard !pcm.isEmpty, pcm.allSatisfy(\.isFinite),
              let peak = pcm.lazy.map({ abs($0) }).max(), peak > 0.0001 else {
            throw InferenceError(.invalidRequest, "清理后的音频无效，请更换录音。")
        }
        let rms = sqrt(pcm.reduce(Float.zero) { $0 + $1 * $1 } / Float(pcm.count))
        let gain = min(10, 0.93 / peak, 0.126 / rms)
        return pcm.map { $0 * gain }
    }
}

public enum VoiceChallenge {
    public static let statement = "我同意用我的声音制作有声书"
    public static func generate() -> String { String(format: "%06d", Int.random(in: 0...999_999)) }

    /// 只忽略标点和空格。含否定词、漏字或旧验证码的录音不能通过。
    public static func matches(_ transcript: String, code: String) -> Bool {
        guard code.utf8.count == 6, code.utf8.allSatisfy({ (48...57).contains($0) }) else { return false }
        let digits = Dictionary(uniqueKeysWithValues: zip("零一二三四五六七八九幺〇", "012345678910"))
        let text = String(transcript.filter { !$0.isWhitespace && !$0.isPunctuation }.map { digits[$0] ?? $0 })
        return text == statement + code
    }
}

public struct ReferenceReport: Codable, Sendable {
    public let pcm: Data
    public let startFrame: Int
    public let remarks: [String]
    public let filtered: Bool

    public init(pcm: Data, startFrame: Int, remarks: [String], filtered: Bool) {
        self.pcm = pcm
        self.startFrame = startFrame
        self.remarks = remarks
        self.filtered = filtered
    }
}

extension ModelCatalog {
    public var speechDetector: URL? { snapshot("mlx-community/silero-vad", holding: "config.json") }
    public var speechFilter: URL? { snapshot("mlx-community/DeepFilterNet-mlx", holding: "v3/config.json") }

    private func snapshot(_ repository: String, holding file: String) -> URL? {
        snapshots(for: repository).first { FileManager.default.fileExists(atPath: $0.appendingPathComponent(file).path) }
    }
}
