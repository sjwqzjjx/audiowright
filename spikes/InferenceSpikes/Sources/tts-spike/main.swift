// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

// M0 ②：Qwen3-TTS 三种模式 + ASR 回听。
//
// tts-spike --mode custom --model <dir> --input <json> --out <dir>
// tts-spike --mode clone  --model <dir> --input <json> --out <dir> --ref-wav <wav> --ref-text <txt>
// tts-spike --mode design --model <dir> --input <json> --out <dir> [--candidates 3] [--design "描述"]
// tts-spike --mode asr    --model <repo-id> --input <json> --out <dir> [--hub-cache <dir>]

import Foundation
import HuggingFace
import MLX
import MLXAudioCore
import MLXAudioSTT
import MLXAudioTTS
import SpikeKit

let args = Args()
let mode = args.require("mode")
let sentences = loadSentences(args.require("input"))
let outDir = URL(fileURLWithPath: args.require("out"))
try? FileManager.default.createDirectory(at: outDir, withIntermediateDirectories: true)

@MainActor func write(_ samples: [Float], sampleRate: Int, name: String) {
    let url = outDir.appendingPathComponent("\(name).wav")
    do {
        try AudioUtils.writeWavFile(samples: samples, sampleRate: sampleRate, fileURL: url)
    } catch {
        fail("写 \(url.path) 失败：\(error)")
    }
}

@MainActor func runTTS() async throws {
    let load = Stopwatch()
    let model = try await TTS.loadModel(modelRepo: args.require("model"))
    let loadSeconds = load.seconds
    var refAudio: MaterializedArray?
    var refText: String?
    if mode == "clone" {
        let refURL = URL(fileURLWithPath: args.require("ref-wav"))
        refAudio = try loadAudioArray(from: refURL, sampleRate: model.sampleRate).1
        refText = try String(contentsOfFile: args.require("ref-text"), encoding: .utf8)
            .trimmingCharacters(in: .whitespacesAndNewlines)
    }
    let candidates = mode == "design" ? Int(args["candidates"] ?? "3") ?? 3 : 1
    var audioSeconds = 0.0
    let gen = Stopwatch()
    for s in sentences {
        for c in 0..<candidates {
            MLXRandom.seed(UInt64(1000 + c))
            // design 模式：--design 给定时所有句子用同一个描述；否则用句子自带的 voice
            let voice: String? = switch mode {
            case "custom": s.voice
            case "design": args["design"] ?? s.voice
            default: nil
            }
            let audio = try await model.generate(
                text: s.text, voice: voice, refAudio: refAudio, refText: refText, language: s.lang)
            let samples = audio.asArray(Float.self)
            audioSeconds += Double(samples.count) / Double(model.sampleRate)
            write(samples, sampleRate: model.sampleRate, name: candidates > 1 ? "\(s.id)-\(c)" : s.id)
            print("✓ \(s.id) \(candidates > 1 ? "候选 \(c)" : "") \(String(format: "%.1f", Double(samples.count) / Double(model.sampleRate)))s")
        }
    }
    let genSeconds = gen.seconds
    Metrics.emit([
        "first_load_s": loadSeconds,
        "rtf": genSeconds / max(audioSeconds, 0.001),
        "audio_s": audioSeconds,
        "peak_memory_mb": Metrics.peakMemoryMB(),
        "sentences": Double(sentences.count),
    ])
}

@MainActor func runASR() async throws {
    let hub = URL(fileURLWithPath: args["hub-cache"] ?? "/Volumes/dataspace/huggingface/hub")
    let model = try await Qwen3ASRModel.fromPretrained(args.require("model"), cache: HubCache(cacheDirectory: hub))
    var transcripts: [String: String] = [:]
    for s in sentences {
        let url = outDir.appendingPathComponent("\(s.id).wav")
        let (_, audio) = try loadAudioArray(from: url, sampleRate: 16_000)
        transcripts[s.id] = model.generate(audio: audio, language: s.lang).text
    }
    let data = try JSONSerialization.data(withJSONObject: transcripts, options: [.prettyPrinted, .sortedKeys])
    try data.write(to: outDir.appendingPathComponent("asr.json"))
}

do {
    switch mode {
    case "custom", "clone", "design": try await runTTS()
    case "asr": try await runASR()
    default: fail("未知的 --mode \(mode)")
    }
} catch {
    fail("\(error)")
}
