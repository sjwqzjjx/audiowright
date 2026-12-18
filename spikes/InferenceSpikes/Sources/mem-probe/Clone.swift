// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

// 克隆模式分阶段测量：参考音频处理（prepareReferenceConditioning）和生成（小块流式解码）各自的活跃峰值。
//
// mem-probe --model <Base 模型> --text <句子> --ref-wav <wav> --ref-text <txt> [--lang Chinese]
//           [--decode-interval 0.8] [--cache-limit-mb 512]

import Foundation
import MLX
import MLXAudioCore
import MLXAudioTTS
import SpikeKit

@MainActor func probeClone(refWav: String) async throws {
    let text = args.require("text")
    let lang = args["lang"] ?? "Chinese"
    let interval = Double(args["decode-interval"] ?? "0.8") ?? 0.8
    let refText = try String(contentsOfFile: args.require("ref-text"), encoding: .utf8)
        .trimmingCharacters(in: .whitespacesAndNewlines)

    guard let model = try await TTS.loadModel(modelRepo: args.require("model")) as? Qwen3TTSModel else {
        fail("--ref-wav 只支持 Qwen3-TTS Base 模型")
    }
    eval()
    var result: [String: Double] = ["weights_active_mb": mb(Memory.activeMemory)]
    print("加载后 active \(Int(mb(Memory.activeMemory))) MB")

    let refAudio = try loadAudioArray(from: URL(fileURLWithPath: refWav), sampleRate: model.sampleRate).1
    result["ref_audio_s"] = Double(refAudio.size) / Double(model.sampleRate)

    Memory.clearCache()
    Memory.peakMemory = 0
    let prepClock = Stopwatch()
    let conditioning = try model.prepareReferenceConditioning(refAudio: refAudio, refText: refText, language: lang)
    result["prep_s"] = prepClock.seconds
    result["prep_peak_mb"] = mb(Memory.peakMemory)
    result["after_prep_active_mb"] = mb(Memory.activeMemory)
    print("参考音频处理 峰值 \(Int(mb(Memory.peakMemory))) MB，之后 active \(Int(mb(Memory.activeMemory))) MB")

    for round in ["gen_cold", "gen_warm"] {
        Memory.clearCache()
        Memory.peakMemory = 0
        MLXRandom.seed(1)
        var samples = 0
        let clock = Stopwatch()
        for try await event in model.generateStream(
            text: text, conditioning: conditioning,
            generationParameters: model.defaultGenerationParameters, streamingInterval: interval
        ) {
            if case .audio(let chunk) = event { samples += chunk.size }
        }
        result["\(round)_s"] = clock.seconds
        result["\(round)_peak_mb"] = mb(Memory.peakMemory)
        result["audio_s"] = Double(samples) / Double(model.sampleRate)
        print("\(round) 峰值 \(Int(mb(Memory.peakMemory))) MB，音频 \(String(format: "%.1f", Double(samples) / Double(model.sampleRate))) s")
    }
    Metrics.emit(result)
}
