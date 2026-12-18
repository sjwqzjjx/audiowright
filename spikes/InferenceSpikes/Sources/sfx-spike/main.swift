// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

// M0 ⑥：MOSS-SoundEffect v2.0（4bit）的 Swift 可行性。
// 用的是 xocialize/moss-soundeffect-mlx-swift（Apache-2.0），模型从外置盘的本地快照加载。
//
// sfx-spike --model <dir> --prompt "<英文描述>" --seconds 5 --out <wav> [--steps 100] [--seed 0]

import Foundation
import MLX
import MLXAudioCore
import MossSoundEffectMLX
import SpikeKit

let args = Args()

@MainActor func run() async throws {
    let load = Stopwatch()
    let pipe = try await MossSoundEffectPipeline.load(from: URL(fileURLWithPath: args.require("model")))
    let loadSeconds = load.seconds
    let seconds = Double(args["seconds"] ?? "5") ?? 5
    let steps = Int(args["steps"] ?? "100") ?? 100
    let gen = Stopwatch()
    let audio = try pipe.generate(
        prompt: args.require("prompt"), seconds: seconds, numInferenceSteps: steps,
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
        "peak_memory_mb": Metrics.peakMemoryMB(),
        "steps": Double(steps),
    ])
}

do {
    try await run()
} catch {
    fail("\(error)")
}
