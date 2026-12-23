// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

// M0 ⑥：MOSS-SoundEffect v2.0（4bit）的 Swift 可行性。
// 用的是 xocialize/moss-soundeffect-mlx-swift（Apache-2.0），模型从外置盘的本地快照加载。
//
// sfx-spike --model <dir> (--prompt "<英文描述>" | --prompt-file <文本>) --seconds 5 --out <wav> [--steps 100] [--seed 0]
// App 用 --prompt-file：描述可能来自书稿，命令行参数对本机其他用户可见。

import Foundation
import MLX
import MLXAudioCore
import MossSoundEffectMLX
import SpikeKit

let args = Args()
Metrics.applyCacheLimit(args)

@MainActor func run() async throws {
    let load = Stopwatch()
    let pipe = try await MossSoundEffectPipeline.load(from: URL(fileURLWithPath: args.require("model")))
    let loadSeconds = load.seconds
    let seconds = Double(args["seconds"] ?? "5") ?? 5
    let steps = Int(args["steps"] ?? "100") ?? 100
    let prompt = try args["prompt-file"].map { try String(contentsOfFile: $0, encoding: .utf8) } ?? args.require("prompt")
    let gen = Stopwatch()
    let audio = try pipe.generate(
        prompt: prompt, seconds: seconds, numInferenceSteps: steps,
        seed: UInt64(args["seed"] ?? "0") ?? 0)
    let samples = audio.reshaped([-1]).asType(.float32).asArray(Float.self)
    let genSeconds = gen.seconds
    let out = URL(fileURLWithPath: args.require("out"))
    try FileManager.default.createDirectory(at: out.deletingLastPathComponent(), withIntermediateDirectories: true)
    try AudioUtils.writeWavFile(samples: samples, sampleRate: pipe.sampleRate, fileURL: out)
    print("✓ \(out.path) \(String(format: "%.1f", Double(samples.count) / Double(pipe.sampleRate)))s")
    Metrics.emit([
        "first_load_s": loadSeconds,
        "gen_s": genSeconds,
        "audio_s": Double(samples.count) / Double(pipe.sampleRate),
        "steps": Double(steps),
    ])
}

do {
    try await run()
} catch {
    fail("\(error)")
}
