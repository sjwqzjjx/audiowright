// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

// M0 ⑦：把一整段音频切回句子。
//
// align-spike --model <aligner dir> --audio <wav> --lines <json> --out <boundaries.json> [--no-snap 1]
//
// --lines 是 [{ "text": …, "lang": "Chinese" | "English" }]（tts-sentences.json 的格式兼容）。
// 1. Qwen3-ForcedAligner 对整段做字级（中文）/词级（英文）对齐；
// 2. 用同样的分词规则数出每句的 token 数，顺序聚合成句级起止；
// 3. 吸附到静音：每个边界 ±120 ms 内找能量最低的 20 ms 窗口，取窗口中心（--no-snap 关闭）。
// 4. 第一句起点、最后一句终点延伸到整段的开头和结尾。

import Foundation
import MLX
import MLXAudioCore
import MLXAudioSTT
import SpikeKit

struct Line: Decodable {
    let text: String
    let lang: String
}

struct Boundary: Encodable {
    let index: Int
    let start_ms: Int
    let end_ms: Int
}

let args = Args()
Metrics.applyCacheLimit(args)
let sampleRate = 16_000
let snapRadiusMs = 120
let snapWindowMs = 20

@MainActor func run() async throws {
    let lines = try JSONDecoder().decode([Line].self, from: Data(contentsOf: URL(fileURLWithPath: args.require("lines"))))
    guard let language = lines.first?.lang, lines.allSatisfy({ $0.lang == language }) else {
        fail("--lines 必须非空且只含一种语言（对齐模型一次只接受一种语言）")
    }
    let load = Stopwatch()
    let model = try await Qwen3ForcedAlignerModel.fromModelDirectory(URL(fileURLWithPath: args.require("model")))
    let loadSeconds = load.seconds
    let (_, audio) = try loadAudioArray(from: URL(fileURLWithPath: args.require("audio")), sampleRate: sampleRate)
    let samples = audio.asArray(Float.self)

    let gen = Stopwatch()
    let joiner = language == "Chinese" ? "" : " "
    let result = model.generate(audio: audio, text: lines.map(\.text).joined(separator: joiner), language: language)
    let alignSeconds = gen.seconds

    var boundaries = try sentenceBoundaries(lines: lines, language: language, items: result.items)
    if args["no-snap"] == nil {
        boundaries = boundaries.map {
            Boundary(index: $0.index, start_ms: snap($0.start_ms, samples), end_ms: snap($0.end_ms, samples))
        }
    }
    boundaries = extendToEdges(boundaries, durationMs: samples.count * 1000 / sampleRate)
    let data = try JSONEncoder().encode(boundaries)
    try data.write(to: URL(fileURLWithPath: args.require("out")))
    Metrics.emit([
        "first_load_s": loadSeconds,
        "align_s": alignSeconds,
        "audio_s": Double(samples.count) / Double(sampleRate),
        "items": Double(result.items.count),
    ])
}

/// 第一句的起点和最后一句的终点没有相邻句子可以对照，对齐器在这里容易把句尾的弱音（如中文句末字的拖音）切掉。
/// 直接延伸到整段的开头和结尾：多带一点首尾静音没有坏处。
func extendToEdges(_ boundaries: [Boundary], durationMs: Int) -> [Boundary] {
    guard let first = boundaries.first, let last = boundaries.last else { return boundaries }
    return boundaries.map { b in
        Boundary(index: b.index,
                 start_ms: b.index == first.index ? 0 : b.start_ms,
                 end_ms: b.index == last.index ? durationMs : b.end_ms)
    }
}

/// 每句的 token 数与对齐器内部分词一致，按顺序把字级结果分给各句。
func sentenceBoundaries(lines: [Line], language: String, items: [ForcedAlignItem]) throws -> [Boundary] {
    let processor = ForceAlignProcessor()
    let counts = lines.map { processor.encodeTimestamp(text: $0.text, language: language).0.count }
    guard counts.reduce(0, +) == items.count else {
        fail("对齐结果有 \(items.count) 个 token，各句分词合计 \(counts.reduce(0, +)) 个，对不上")
    }
    var cursor = 0
    return counts.enumerated().map { index, count in
        defer { cursor += count }
        guard count > 0 else {
            let t = cursor < items.count ? items[cursor].startTime : items.last?.endTime ?? 0
            return Boundary(index: index, start_ms: Int(t * 1000), end_ms: Int(t * 1000))
        }
        return Boundary(index: index,
                        start_ms: Int(items[cursor].startTime * 1000),
                        end_ms: Int(items[cursor + count - 1].endTime * 1000))
    }
}

/// 在 ms ± snapRadiusMs 内找能量最低的 snapWindowMs 窗口，返回窗口中心（毫秒）。
func snap(_ ms: Int, _ samples: [Float]) -> Int {
    let perMs = sampleRate / 1000
    let window = snapWindowMs * perMs
    let lo = max(0, (ms - snapRadiusMs) * perMs - window / 2)
    let hi = min(samples.count - window, (ms + snapRadiusMs) * perMs - window / 2)
    guard lo < hi else { return ms }
    var best = (energy: Float.infinity, start: lo)
    var start = lo
    while start <= hi {
        let energy = samples[start..<(start + window)].reduce(0) { $0 + $1 * $1 }
        if energy < best.energy { best = (energy, start) }
        start += perMs  // 1 ms 步长
    }
    return (best.start + window / 2) / perMs
}

do {
    try await run()
} catch {
    fail("\(error)")
}
