// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// 1–4 通道吞吐与内存基准（只在本地、设置 AW_BENCH=1 时运行）：
// TEST_RUNNER_AW_BENCH=1 scripts/test-inference.sh -only-testing:AudiowrightTests/InferenceLaneBenchmarkTests/testLaneScalingBenchmark

import AWInferenceProtocol
import Darwin
import XCTest
@testable import Audiowright

/// 一档（通道数）的汇总结果。
private struct LaneBenchResult {
    let lanes: Int
    let walls: [Double]
    let audio: Double
    let avgBusy: Double
    let sumWorkerPeakMB: Int
    let maxWorkerPeakMB: Int

    var throughputs: [Double] { walls.map { audio / $0 } }
    var medianThroughput: Double { LaneBenchResult.median(throughputs) }

    static func median(_ values: [Double]) -> Double {
        let sorted = values.sorted()
        guard !sorted.isEmpty else { return 0 }
        return sorted.count % 2 == 1 ? sorted[sorted.count / 2] : (sorted[sorted.count / 2 - 1] + sorted[sorted.count / 2]) / 2
    }
}

final class InferenceLaneBenchmarkTests: XCTestCase {
    private var modelsRoot = ""
    private var sentences: [FixtureSentence] = []

    override func setUp() async throws {
        guard ProcessInfo.processInfo.environment["AW_BENCH"] == "1" else {
            throw XCTSkip("未设置 AW_BENCH=1，跳过通道基准")
        }
        modelsRoot = try LiveService.requireModels()
        sentences = try LiveService.sentences()
        await LiveService.killLeftovers()
    }

    override func tearDown() async throws {
        await LiveService.killLeftovers()
    }

    private func synthesizeAll(_ client: InferenceClient, _ requests: [SynthesisRequest]) async throws -> [SynthesisOutput] {
        try await withThrowingTaskGroup(of: (Int, SynthesisOutput).self) { group in
            for (index, request) in requests.enumerated() {
                group.addTask { (index, try await client.synthesize(request)) }
            }
            var outputs = [SynthesisOutput?](repeating: nil, count: requests.count)
            for try await (index, output) in group { outputs[index] = output }
            return outputs.compactMap { $0 }
        }
    }

    /// 跑一档：reconfigure、预热、rounds 轮 18 句；返回汇总。
    private func runTier(
        client: InferenceClient, limit: MemoryLimitBox, limitMB: Int,
        model: ModelID, lanes: Int, rounds: Int
    ) async throws -> LaneBenchResult {
        limit.limitMB = limitMB
        let status = try await client.reconfigure()
        // 0.6B 对照：请求里显式指定模型，status 的模型以服务回报为准，在预热后再断言
        let explicit: ModelID? = model == .qwen3CustomVoice1_7B ? nil : model
        if explicit == nil {
            XCTAssertEqual(status.modelID, model)
            XCTAssertEqual(status.lanes, lanes)
        }
        let batch = Array(sentences.prefix(9)) + Array(sentences.prefix(9))
        let warm = try XCTUnwrap(sentences.first { $0.id == "zh-narr-3" })
        func request(_ item: FixtureSentence) -> SynthesisRequest {
            var r = item.request()
            r.model = explicit
            return r
        }
        _ = try await synthesizeAll(client, (0..<lanes).map { _ in request(warm) })
        let warmed = try await client.status()
        XCTAssertEqual(warmed.modelID, model)
        XCTAssertEqual(warmed.lanes, lanes)

        let clock = ContinuousClock()
        var walls: [Double] = []
        var audio = 0.0
        var busySamples: [Int] = []
        for _ in 0..<rounds {
            let sampler = Task { () -> [Int] in
                var samples: [Int] = []
                while !Task.isCancelled {
                    if let s = try? await client.status() {
                        samples.append(s.workers.filter { $0.state == .busy }.count)
                    }
                    try? await Task.sleep(for: .milliseconds(250))
                }
                return samples
            }
            var outputs: [SynthesisOutput] = []
            let elapsed = try await clock.measure {
                outputs = try await synthesizeAll(client, batch.map(request))
            }
            sampler.cancel()
            busySamples += await sampler.value
            XCTAssertEqual(outputs.count, 18)
            walls.append(LiveService.seconds(elapsed))
            audio = outputs.reduce(0) { $0 + $1.metadata.audioSeconds }
        }
        let final = try await client.status()
        let peaks = final.workers.compactMap(\.peakMemoryMB)
        let avgBusy = busySamples.isEmpty ? 0 : Double(busySamples.reduce(0, +)) / Double(busySamples.count)
        return LaneBenchResult(
            lanes: lanes, walls: walls, audio: audio, avgBusy: avgBusy,
            sumWorkerPeakMB: peaks.reduce(0, +), maxWorkerPeakMB: peaks.max() ?? 0)
    }

    private func report(_ tag: String, _ r: LaneBenchResult, baseline: Double?) -> Double {
        let median = r.medianThroughput
        let speedup = baseline.map { median / $0 } ?? 1
        let tps = r.throughputs
        let perRound = zip(r.walls, tps).map { String(format: "%.1f/%.2f", $0, $1) }.joined(separator: ",")
        print(String(
            format: "M1-BENCH %@ lanes=%d wall=%.2fs audio=%.1fs throughput=%.3f(min %.3f max %.3f) speedup=%.2f perLaneEff=%.2f avgBusy=%.2f sumWorkerPeakMB=%d maxWorkerPeakMB=%d rounds(wall/throughput)=%@",
            tag, r.lanes, LaneBenchResult.median(r.walls), r.audio, median, tps.min() ?? 0, tps.max() ?? 0,
            speedup, speedup / Double(r.lanes), r.avgBusy, r.sumWorkerPeakMB, r.maxWorkerPeakMB, perRound))
        return median
    }

    func testLaneScalingBenchmark() async throws {
        let limit = MemoryLimitBox(LiveService.singleLargeLaneMB)
        let client = LiveService.makeClient(modelsRoot: modelsRoot, limit: limit, maxLanes: MaxLanesBox(4))

        // 1.7B：上限 4600 × lanes 对应 1/2/3/4 通道，每档 3 轮
        var base17: Double?
        for lanes in 1...4 {
            let result = try await runTier(
                client: client, limit: limit, limitMB: 4600 * lanes,
                model: .qwen3CustomVoice1_7B, lanes: lanes, rounds: 3)
            let median = report("1.7B", result, baseline: base17)
            if base17 == nil { base17 = median }
        }

        // 0.6B 对照：显式指定 model；每通道估算 3600MB，上限 3600 × lanes，1/2/4 通道各 1 轮
        var base06: Double?
        for lanes in [1, 2, 4] {
            let result = try await runTier(
                client: client, limit: limit, limitMB: 3600 * lanes,
                model: .qwen3CustomVoice0_6B, lanes: lanes, rounds: 1)
            let median = report("0.6B", result, baseline: base06)
            if base06 == nil { base06 = median }
        }
    }
}
