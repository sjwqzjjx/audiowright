// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

// M1 实测：同一进程里同时跑几路 Qwen3-TTS 生成，总速度能不能提高、内存多少、输出是否和串行一致。
//
// concurrency-probe --model <dir> --lanes <N> --input <sentences.json> --out <dir>
//                   [--repeat 2] [--decode-interval 0.8] [--cache-limit-mb 512] [--skip-long 1] [--streams 1]
//
// 每路单独加载一份模型（解码器的流式状态存在模型对象里，不能多路共用一份）。
// 每句用 withRandomState(RandomState(seed: 1000 + 序号)) 固定随机数，和并发顺序无关。
// 先串行跑一遍写到 <out>/serial/，再用 N 路并发跑同一批写到 <out>/parallel/，最后打一行 M0-METRICS。
// 进程峰值不能清零，所以每个 N 用单独的进程跑（见 run-concurrency.sh）。

import Foundation
import MLX
import MLXAudioCore
import MLXAudioTTS
import SpikeKit

let args = Args()
Metrics.applyCacheLimit(args)

struct Job: Sendable {
    let index: Int
    let id: String
    let text: String
    let voice: String?
    let lang: String
}

func mb(_ bytes: Int) -> Double { Double(bytes) / 1_048_576 }

/// 合成一句（流式小块解码），随机数状态只在这次调用里生效。
func synthesize(_ model: Qwen3TTSModel, _ job: Job, interval: Double) async throws -> [Float] {
    try await withRandomState(MLXRandom.RandomState(seed: UInt64(1000 + job.index))) {
        var samples = [Float]()
        for try await event in model.generateStream(
            text: job.text, voice: job.voice, refAudio: nil, refText: nil, language: job.lang,
            generationParameters: model.defaultGenerationParameters, streamingInterval: interval
        ) {
            if case .audio(let chunk) = event { samples += chunk.asArray(Float.self) }
        }
        return samples
    }
}

/// 多路并发：每路一个模型，从共享队列里取句子。
actor JobQueue {
    private var pending: [Job]
    init(_ jobs: [Job]) { pending = jobs.reversed() }
    func next() -> Job? { pending.popLast() }
}

func runParallel(_ models: [Qwen3TTSModel], _ jobs: [Job], interval: Double, separateStreams: Bool) async throws -> [Int: [Float]] {
    let queue = JobQueue(jobs)
    return try await withThrowingTaskGroup(of: [(Int, [Float])].self) { group in
        for model in models {
            group.addTask {
                let work = {
                    var done: [(Int, [Float])] = []
                    while let job = await queue.next() {
                        done.append((job.index, try await synthesize(model, job, interval: interval)))
                    }
                    return done
                }
                // 每路各用一个新的 GPU 流（task-local，会被 generateStream 内部的 Task 继承）；
                // 不开时所有路共用全局默认流，GPU 上实际是排队执行
                return separateStreams ? try await Stream.withNewDefaultStream { try await work() } : try await work()
            }
        }
        var all: [Int: [Float]] = [:]
        for try await part in group { part.forEach { all[$0.0] = $0.1 } }
        return all
    }
}

func write(_ results: [Int: [Float]], _ jobs: [Job], sampleRate: Int, dir: URL) throws {
    try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    for job in jobs {
        guard let samples = results[job.index] else { fail("缺少第 \(job.index) 句的结果") }
        try AudioUtils.writeWavFile(samples: samples, sampleRate: sampleRate,
                                    fileURL: dir.appendingPathComponent("\(job.index)-\(job.id).wav"))
    }
}

@MainActor func probe() async throws {
    let lanes = Int(args.require("lanes")) ?? 0
    guard lanes >= 1 else { fail("--lanes 要是正整数") }
    let interval = Double(args["decode-interval"] ?? "0.8") ?? 0.8
    let repeatCount = max(1, Int(args["repeat"] ?? "2") ?? 2)
    let outDir = URL(fileURLWithPath: args.require("out"))
    let sentences = loadSentences(args.require("input"))
        .filter { !(args["skip-long"] == "1" && $0.id.hasSuffix("long")) }
    let jobs = (0..<repeatCount).flatMap { r in sentences.enumerated().map { (i, s) in
        Job(index: r * sentences.count + i, id: s.id, text: s.text, voice: s.voice, lang: s.lang)
    } }

    var models: [Qwen3TTSModel] = []
    for _ in 0..<lanes {
        guard let m = try await TTS.loadModel(modelRepo: args.require("model")) as? Qwen3TTSModel else {
            fail("只支持 Qwen3-TTS")
        }
        models.append(m)
    }
    eval()
    var result: [String: Double] = ["lanes": Double(lanes), "jobs": Double(jobs.count),
                                    "weights_active_mb": mb(Memory.activeMemory)]
    print("加载 \(lanes) 份模型后 active \(Int(mb(Memory.activeMemory))) MB")

    // 预热，避开 Metal 首次编译
    for m in models { _ = try await synthesize(m, Job(index: -1, id: "warm", text: "你好。", voice: "Vivian", lang: "Chinese"), interval: interval) }
    Memory.clearCache()

    Memory.peakMemory = 0
    let serialClock = Stopwatch()
    var serial: [Int: [Float]] = [:]
    for job in jobs { serial[job.index] = try await synthesize(models[0], job, interval: interval) }
    result["serial_s"] = serialClock.seconds
    result["serial_active_peak_mb"] = mb(Memory.peakMemory)
    try write(serial, jobs, sampleRate: models[0].sampleRate, dir: outDir.appendingPathComponent("serial"))
    Memory.clearCache()

    Memory.peakMemory = 0
    let parallelClock = Stopwatch()
    let streams = args["streams"] == "1"
    result["separate_streams"] = streams ? 1 : 0
    let parallel = try await runParallel(models, jobs, interval: interval, separateStreams: streams)
    result["parallel_s"] = parallelClock.seconds
    result["parallel_active_peak_mb"] = mb(Memory.peakMemory)
    try write(parallel, jobs, sampleRate: models[0].sampleRate, dir: outDir.appendingPathComponent("parallel"))

    let audioSeconds = Double(serial.values.map(\.count).reduce(0, +)) / Double(models[0].sampleRate)
    result["audio_s"] = audioSeconds
    result["serial_throughput"] = audioSeconds / result["serial_s"]!
    result["parallel_throughput"] = Double(parallel.values.map(\.count).reduce(0, +)) / Double(models[0].sampleRate) / result["parallel_s"]!
    result["speedup"] = result["serial_s"]! / result["parallel_s"]!

    // 并发结果和串行结果逐句比较
    var sameLength = 0
    var maxDiff: Float = 0
    for job in jobs {
        let a = serial[job.index]!, b = parallel[job.index]!
        if a.count == b.count { sameLength += 1 }
        maxDiff = max(maxDiff, zip(a, b).map { abs($0 - $1) }.max() ?? 0)
    }
    result["same_length"] = Double(sameLength)
    result["max_abs_diff"] = Double(maxDiff)
    print("串行 \(String(format: "%.1f", result["serial_s"]!)) s，\(lanes) 路并发 \(String(format: "%.1f", result["parallel_s"]!)) s，提速 \(String(format: "%.2f", result["speedup"]!))×；长度一致 \(sameLength)/\(jobs.count)，最大差 \(maxDiff)")
    Metrics.emit(result)
}

try await probe()
