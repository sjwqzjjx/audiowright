// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

// M0 ②：Qwen3-TTS 三种模式 + ASR 回听。
//
// tts-spike --mode custom --model <dir> --input <json> --out <dir>
// 通用参数：[--decode-interval 0.8]（流式小块解码，省内存）[--cache-limit-mb 512]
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
Metrics.applyCacheLimit(args)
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
    let decodeInterval: Double? = args["decode-interval"].map { raw in
        guard let v = Double(raw), v > 0 else { fail("--decode-interval 要是正数（秒）：\(raw)") }
        return v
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
            // 给了 --decode-interval 时走流式生成，每隔这么长的音频解码一小块：语音解码器的中间激活
            // 和一次解码的 token 数成正比，整块解码（generate 默认一块最多 300 token）会把 0.6B 的
            // 活跃内存推到 5–8 GB；0.8 秒一块时稳定在约 3 GB，耗时只多约 3%，音频长度不变。
            var samples = [Float]()
            if let interval = decodeInterval {
                for try await event in model.generateStream(
                    text: s.text, voice: voice, refAudio: refAudio, refText: refText, language: s.lang,
                    generationParameters: model.defaultGenerationParameters, streamingInterval: interval
                ) {
                    if case .audio(let chunk) = event { samples += chunk.asArray(Float.self) }
                }
            } else {
                let audio = try await model.generate(
                    text: s.text, voice: voice, refAudio: refAudio, refText: refText, language: s.lang)
                samples = audio.asArray(Float.self)
            }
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
