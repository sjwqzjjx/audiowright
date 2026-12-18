// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

// M0 ④：本机 Qwen3 输出选角 JSON 的稳定性。
//
// llm-json-spike --model <dir> --fixtures <dir> [--runs 5] [--only zh-01] [--guided 1] [--dump <dir>]
//
// 每段跑 runs 次，每次新开会话（temperature 0.3，关闭思考模式）。不合格时把校验错误发回去重试一次。
// --guided：用 MLXGuidedGeneration 按 schema.json 约束解码（句数也写进 schema）。

import Foundation
import MLXHuggingFace
import MLXLLM
import MLXLMCommon
import SpikeKit
import Tokenizers

let args = Args()
let fixturesDir = URL(fileURLWithPath: args.require("fixtures"))
let runs = Int(args["runs"] ?? "5") ?? 5
let guided = args["guided"] != nil
let temperature: Float = 0.3
let maxTokens = 6_000

struct Tally {
    var attempts = 0
    var validFirst = 0
    var validAfterRetry = 0
    var speakerHits = 0
    var speakerTotal = 0
    var outputTokens = 0
    var genSeconds = 0.0
}

@MainActor func run() async throws {
    let load = Stopwatch()
    let container = try await loadModelContainer(
        from: URL(fileURLWithPath: args.require("model")), using: #huggingFaceTokenizerLoader())
    let loadSeconds = load.seconds
    let template = try String(contentsOf: fixturesDir.appendingPathComponent("prompt.md"), encoding: .utf8)
    let fixtures = try loadFixtures(fixturesDir).filter { args["only"] == nil || $0.id == args["only"] }
    var tally = Tally()
    for fixture in fixtures {
        for r in 0..<runs {
            try await runOnce(container, fixture: fixture, prompt: buildPrompt(template: template, lines: fixture.lines),
                              tally: &tally, label: "\(fixture.id)#\(r)")
        }
    }
    Metrics.emit([
        "valid_first_try": Double(tally.validFirst) / Double(max(tally.attempts, 1)),
        "valid_after_retry": Double(tally.validAfterRetry) / Double(max(tally.attempts, 1)),
        "speaker_accuracy": Double(tally.speakerHits) / Double(max(tally.speakerTotal, 1)),
        "tokens_per_s": Double(tally.outputTokens) / max(tally.genSeconds, 0.001),
        "peak_memory_mb": Metrics.peakMemoryMB(),
        "first_load_s": loadSeconds,
        "attempts": Double(tally.attempts),
        "guided": guided ? 1 : 0,
    ])
}

/// 一次“提问”：普通模式走 ChatSession，--guided 走约束解码。两种模式都保留对话历史，便于带着错误重试。
@MainActor final class Asker {
    private let container: ModelContainer
    private let schema: String
    private lazy var session = ChatSession(
        container,
        generateParameters: GenerateParameters(maxTokens: maxTokens, temperature: temperature),
        additionalContext: ["enable_thinking": false])
    private var history: [(role: String, content: String)] = []

    init(_ container: ModelContainer, schema: String) {
        self.container = container
        self.schema = schema
    }

    func ask(_ prompt: String) async throws -> String {
        guard guided else { return try await session.respond(to: prompt) }
        history.append(("user", prompt))
        let output = try await Guided.respond(
            container, turns: history, schema: schema, temperature: temperature, maxTokens: maxTokens)
        history.append(("assistant", output))
        return output
    }
}

@MainActor func runOnce(_ container: ModelContainer, fixture: Fixture, prompt: String,
                        tally: inout Tally, label: String) async throws {
    let schema = Guided.schema(count: fixture.lines.count)
    let asker = Asker(container, schema: schema)
    tally.attempts += 1
    var (result, problem) = try await ask(asker, prompt, container, &tally, fixture.lines.count, dumpAs: label)
    if problem == nil { tally.validFirst += 1 }
    if let first = problem {
        print("  \(label) 首次不合格：\(first.prefix(160))")
        (result, problem) = try await ask(
            asker, "你的输出不合格：\(first)\n请重新输出完整的 JSON，只输出 JSON。", container, &tally, fixture.lines.count,
            dumpAs: label + "-retry")
    }
    guard problem == nil, let result else {
        print("✗ \(label) 重试后仍不合格：\(problem?.prefix(160) ?? "")")
        return
    }
    tally.validAfterRetry += 1
    let (hits, total) = speakerHits(result, gold: fixture.gold)
    tally.speakerHits += hits
    tally.speakerTotal += total
    print("✓ \(label) 说话人 \(hits)/\(total)")
}

@MainActor func ask(_ asker: Asker, _ prompt: String, _ container: ModelContainer,
                    _ tally: inout Tally, _ count: Int, dumpAs: String) async throws -> (CastingResult?, String?) {
    let gen = Stopwatch()
    let output = try await asker.ask(prompt)
    if let dir = args["dump"] {
        try FileManager.default.createDirectory(atPath: dir, withIntermediateDirectories: true)
        try output.write(toFile: "\(dir)/\(dumpAs).json", atomically: true, encoding: .utf8)
    }
    tally.genSeconds += gen.seconds
    tally.outputTokens += await container.perform { $0.tokenizer.encode(text: output).count }
    return Validation.check(output, expectedCount: count)
}

do {
    try await run()
} catch {
    fail("\(error)")
}
