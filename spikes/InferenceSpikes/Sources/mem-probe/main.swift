// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

// M1 排查：Qwen3-TTS 合成时活跃内存峰值出在哪一段。
//
// mem-probe --model <dir> --text <句子> [--voice "Vivian, 语气自然"] [--lang Chinese] [--cache-limit-mb 512]
// 克隆模式（给了 --ref-wav）见 Clone.swift。
//
// 同一句话依次跑三种方式，每次前后重置 MLX 峰值统计，打印活跃内存（不含缓存）：
//   full     ：generate()，先自回归生成全部 token，再一次性解码（每块最多 300 token）
//   stream2  ：generateStream，每 2 秒（25 token）解码一次
//   stream032：generateStream，每 0.32 秒（4 token）解码一次
// 流式的 info 事件在生成循环结束时发出，它的 peakMemoryUsage 是“生成 + 小块解码”的峰值。

import Foundation
import MLX
import MLXAudioCore
import MLXAudioTTS
import SpikeKit

let args = Args()
Metrics.applyCacheLimit(args)

func mb(_ bytes: Int) -> Double { Double(bytes) / 1_048_576 }

@MainActor func probe() async throws {
    let text = args.require("text")
    let voice = args["voice"] ?? "Vivian, 语气自然"
    let lang = args["lang"] ?? "Chinese"

    let model = try await TTS.loadModel(modelRepo: args.require("model"))
    eval()
    let weightsMB = mb(Memory.activeMemory)
    print("加载后 active \(Int(weightsMB)) MB")
    var result: [String: Double] = ["weights_active_mb": weightsMB]

    // 预热一次，避开 Metal 首次编译
    _ = try await model.generate(text: "你好。", voice: voice, refAudio: nil, refText: nil, language: lang)
    Memory.clearCache()

    MLXRandom.seed(1)
    Memory.peakMemory = 0
    let fullClock = Stopwatch()
    let audio = try await model.generate(text: text, voice: voice, refAudio: nil, refText: nil, language: lang)
    result["full_s"] = fullClock.seconds
    let fullSamples = audio.asArray(Float.self)
    let seconds = Double(fullSamples.count) / Double(model.sampleRate)
    result["full_peak_mb"] = mb(Memory.peakMemory)
    result["audio_s"] = seconds
    if let dir = args["out"] {
        try FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
        try AudioUtils.writeWavFile(samples: fullSamples, sampleRate: model.sampleRate,
                                    fileURL: URL(fileURLWithPath: dir).appendingPathComponent("full.wav"))
    }
    print("full      峰值 \(Int(mb(Memory.peakMemory))) MB，音频 \(String(format: "%.1f", seconds)) s")
    Memory.clearCache()

    for (label, interval) in [("stream2", 2.0), ("stream08", 0.8), ("stream032", 0.32)] {
        MLXRandom.seed(1)
        Memory.peakMemory = 0
        var genPeakGB = 0.0
        var tokens = 0
        var streamed = [Float]()
        let clock = Stopwatch()
        for try await event in model.generateStream(
            text: text, voice: voice, refAudio: nil, refText: nil, language: lang,
            generationParameters: model.defaultGenerationParameters, streamingInterval: interval
        ) {
            switch event {
            case .info(let info):
                genPeakGB = info.peakMemoryUsage
                tokens = info.generationTokenCount
            case .audio(let chunk):
                streamed += chunk.asArray(Float.self)
            default:
                break
            }
        }
        result["\(label)_s"] = clock.seconds
        // 和整块解码的结果比：同一个随机种子，token 序列相同时只差在解码分块
        let n = min(streamed.count, fullSamples.count)
        let maxDiff = zip(streamed.prefix(n), fullSamples.prefix(n)).map { abs($0 - $1) }.max() ?? 0
        let rms = sqrt(fullSamples.prefix(n).map { $0 * $0 }.reduce(0, +) / Float(max(n, 1)))
        result["\(label)_len_diff"] = Double(streamed.count - fullSamples.count)
        result["\(label)_max_abs_diff"] = Double(maxDiff)
        result["full_rms"] = Double(rms)
        if let dir = args["out"] {
            try AudioUtils.writeWavFile(samples: streamed, sampleRate: model.sampleRate,
                                        fileURL: URL(fileURLWithPath: dir).appendingPathComponent("\(label).wav"))
        }
        result["\(label)_peak_mb"] = mb(Memory.peakMemory)
        result["\(label)_gen_peak_mb"] = genPeakGB * 1e9 / 1_048_576
        result["tokens"] = Double(tokens)
        print("\(label) 峰值 \(Int(mb(Memory.peakMemory))) MB（生成循环结束时 \(Int(genPeakGB * 1e9 / 1_048_576)) MB），\(tokens) token")
        Memory.clearCache()
    }
    Metrics.emit(result)
}

if let refWav = args["ref-wav"] {
    try await probeClone(refWav: refWav)
} else {
    try await probe()
}
