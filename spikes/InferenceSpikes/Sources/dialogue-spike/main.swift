// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

// M0 ⑤：对话整段合成的 Swift 备选。
//
// dialogue-spike --engine vibevoice|mosstts --model <dir> --scene <json> --out <wav> [--hub-cache <dir>]
//
// vibevoice：脚本写成 "Speaker N: ..."，每个说话人一段参考音频（按首次出场顺序）。
// mosstts：脚本写成 "[S1] ... [S2] ..."；Swift 版只支持单段参考，这里不传参考（generation 模式）。
// 模型从本地目录加载；MOSS 缺的 audio tokenizer 会下载到 --hub-cache（默认外置盘）。

import Foundation
import HuggingFace
import MLX
import MLXAudioCore
import MLXAudioTTS
import SpikeKit

struct Scene: Decodable, Sendable {
    struct Speaker: Decodable, Sendable {
        let id: String
        let ref_wav: String
        let ref_text: String
    }

    struct Line: Decodable, Sendable {
        let speaker: String
        let text: String
    }

    let id: String
    let lang: String
    let speakers: [Speaker]
    let lines: [Line]
}

let args = Args()
let engine = args.require("engine")
let modelDir = URL(fileURLWithPath: args.require("model"))
let outURL = URL(fileURLWithPath: args.require("out"))
let hub = HubCache(cacheDirectory: URL(fileURLWithPath: args["hub-cache"] ?? "/Volumes/dataspace/huggingface/hub"))
// scene 里的 ref_wav 是相对仓库根目录的路径
let repoRoot = URL(fileURLWithPath: args["repo-root"] ?? FileManager.default.currentDirectoryPath)

@MainActor func loadScene() -> Scene {
    let path = args.require("scene")
    do {
        return try JSONDecoder().decode(Scene.self, from: Data(contentsOf: URL(fileURLWithPath: path)))
    } catch {
        fail("读 \(path) 失败：\(error)")
    }
}

/// 说话人按首次出场顺序编号：S? → 1, 2, …
func speakerOrder(_ scene: Scene) -> [String] {
    scene.lines.reduce(into: [String]()) { order, line in
        if !order.contains(line.speaker) { order.append(line.speaker) }
    }
}

@MainActor func run() async throws {
    let scene = loadScene()
    let order = speakerOrder(scene)
    let load = Stopwatch()
    let gen: Stopwatch
    let samples: [Float]
    let sampleRate: Int
    switch engine {
    case "vibevoice":
        let model = try await VibeVoiceTTSModel.fromModelDirectory(modelDir, cache: hub)
        let loadSeconds = load.seconds
        let script = scene.lines
            .map { "Speaker \(order.firstIndex(of: $0.speaker)! + 1): \($0.text)" }
            .joined(separator: "\n")
        var refs: [MaterializedArray] = []
        var refRate = model.sampleRate
        for id in order {
            guard let spk = scene.speakers.first(where: { $0.id == id }) else { fail("场景里没有说话人 \(id)") }
            let (rate, audio) = try loadAudioArray(from: repoRoot.appendingPathComponent(spk.ref_wav))
            refs.append(audio)
            refRate = rate
        }
        print("load_s=\(loadSeconds)")
        gen = Stopwatch()
        let audio = try await model.generate(
            text: script, referenceAudio: refs, referenceSampleRate: refRate,
            generationParameters: GenerateParameters(maxTokens: 4_096, seed: 42))
        samples = audio.asArray(Float.self)
        sampleRate = model.sampleRate
        emit(loadSeconds: loadSeconds, gen: gen, samples: samples, sampleRate: sampleRate, lines: scene.lines.count)
    case "mosstts":
        let model = try await MossTTSModel.fromModelDirectory(modelDir, cache: hub)
        let loadSeconds = load.seconds
        let script = scene.lines
            .map { "[S\(order.firstIndex(of: $0.speaker)! + 1)] \($0.text)" }
            .joined(separator: " ")
        gen = Stopwatch()
        MLXRandom.seed(42)
        let audio = try await model.generate(
            text: script, voice: nil, refAudio: nil, refText: nil, language: scene.lang,
            generationParameters: GenerateParameters(maxTokens: 4_096, temperature: 1.1, topP: 0.9))
        samples = audio.asArray(Float.self)
        sampleRate = model.sampleRate
        emit(loadSeconds: loadSeconds, gen: gen, samples: samples, sampleRate: sampleRate, lines: scene.lines.count)
    default:
        fail("未知的 --engine \(engine)（可选 vibevoice、mosstts）")
    }
    try FileManager.default.createDirectory(
        at: outURL.deletingLastPathComponent(), withIntermediateDirectories: true)
    try AudioUtils.writeWavFile(samples: samples, sampleRate: sampleRate, fileURL: outURL)
    print("✓ \(outURL.path) \(String(format: "%.1f", Double(samples.count) / Double(sampleRate)))s")
}

func emit(loadSeconds: Double, gen: Stopwatch, samples: [Float], sampleRate: Int, lines: Int) {
    let genSeconds = gen.seconds
    let audioSeconds = Double(samples.count) / Double(sampleRate)
    Metrics.emit([
        "first_load_s": loadSeconds,
        "rtf": genSeconds / max(audioSeconds, 0.001),
        "audio_s": audioSeconds,
        "peak_memory_mb": Metrics.peakMemoryMB(),
        "lines": Double(lines),
    ])
}

do {
    try await run()
} catch {
    fail("\(error)")
}
