// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// 本机 LLM 真模型集成测试（只在本地跑）：scripts/test-inference.sh 传 TEST_RUNNER_AW_MODELS_DIR，
// 测试宿主里看到 AW_MODELS_DIR；没有它或缺 LLM 模型时跳过。

import AWInferenceProtocol
import Darwin
import XCTest
@testable import Audiowright

// MARK: - 共用工具

extension LiveService {
    static var llmWorkerPath: String {
        Bundle.main.bundleURL
            .appendingPathComponent("Contents/XPCServices/InferenceService.xpc/Contents/MacOS/aw-llm-worker")
            .resolvingSymlinksInPath().path
    }

    static func killLlmLeftovers() async {
        let targets = pids(executable: llmWorkerPath)
        for pid in targets { kill(pid, SIGKILL) }
        _ = await waitGone(targets, timeout: .seconds(5))
    }

    /// 进程当前的物理内存占用（MB，phys_footprint）；进程已不在返回 nil。
    static func footprintMB(_ pid: pid_t) -> Int? {
        var info = rusage_info_v4()
        let result = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: rusage_info_t?.self, capacity: 1) { proc_pid_rusage(pid, RUSAGE_INFO_V4, $0) }
        }
        guard result == 0 else { return nil }
        return Int(info.ri_phys_footprint / (1024 * 1024))
    }
}

/// scripts/fixtures/casting 的一段文本与提示词。
struct CastingFixture {
    let id: String
    let lines: [String]
    let prompt: String
    /// schema.json 原文，segments 用 minItems = maxItems = 句数锁定（字符串替换，不经 JSON 往返）。
    let schema: String

    static var directory: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("scripts/fixtures/casting")
    }

    static func load(_ id: String) throws -> CastingFixture {
        let lines = try String(contentsOf: directory.appendingPathComponent("\(id).txt"), encoding: .utf8)
            .split(separator: "\n").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        let template = try String(contentsOf: directory.appendingPathComponent("prompt.md"), encoding: .utf8)
        let numbered = lines.enumerated().map { "[\($0.offset)] \($0.element)" }.joined(separator: "\n")
        let prompt = template
            .replacingOccurrences(of: "{{COUNT}}", with: "\(lines.count)")
            .replacingOccurrences(of: "{{LAST}}", with: "\(lines.count - 1)")
            .replacingOccurrences(of: "{{LINES}}", with: numbered)
        let raw = try String(contentsOf: directory.appendingPathComponent("schema.json"), encoding: .utf8)
        let anchor = #""segments": {"# + "\n" + #"      "type": "array","#
        guard raw.contains(anchor) else { throw XCTSkip("schema.json 的格式变了，找不到 segments 锚点") }
        let schema = raw.replacingOccurrences(
            of: anchor, with: anchor + #" "minItems": \#(lines.count), "maxItems": \#(lines.count),"#)
        return CastingFixture(id: id, lines: lines, prompt: prompt, schema: schema)
    }

    func request(model: LlmModelID?) -> LlmRequest {
        LlmRequest(id: UUID().uuidString, system: "你是有声书的选角助手，只输出 JSON。", user: prompt,
                   schemaJSON: schema, maxTokens: 6000, temperature: 0.3, seed: 42, model: model)
    }

    /// 输出能解析、顶层两个字段齐全、segments 句数正确；返回 (segments 数, characters 数)。
    func check(_ text: String, file: StaticString = #filePath, line: UInt = #line) throws -> (Int, Int) {
        let object = try JSONSerialization.jsonObject(with: Data(text.utf8))
        let root = try XCTUnwrap(object as? [String: Any], "顶层应是对象", file: file, line: line)
        let segments = try XCTUnwrap(root["segments"] as? [[String: Any]], "缺 segments", file: file, line: line)
        let characters = try XCTUnwrap(root["characters"] as? [[String: Any]], "缺 characters", file: file, line: line)
        XCTAssertEqual(segments.count, lines.count, "segments 句数", file: file, line: line)
        for (index, segment) in segments.enumerated() {
            XCTAssertNotNil(segment["kind"] as? String, "第 \(index) 句缺 kind", file: file, line: line)
            XCTAssertNotNil(segment["emotion"] as? String, "第 \(index) 句缺 emotion", file: file, line: line)
        }
        return (segments.count, characters.count)
    }
}

/// 后台每 50 ms 采样一次服务与两类工作进程：是否同时存在、合计内存峰值。
final class ProcessSampler: @unchecked Sendable {
    struct Report {
        var samples = 0
        var overlaps = 0
        var sawTts = false
        var sawLlm = false
        var peakTotalMB = 0
        var peakServiceMB = 0
        var peakTtsMB = 0
        var peakLlmMB = 0
    }

    private let lock = NSLock()
    private var report = Report()
    private var task: Task<Void, Never>?

    func start() {
        task = Task.detached { [self] in
            while !Task.isCancelled {
                sampleOnce()
                try? await Task.sleep(for: .milliseconds(50))
            }
        }
    }

    func stop() -> Report {
        task?.cancel()
        sampleOnce()
        return lock.withLock { report }
    }

    private func sampleOnce() {
        func total(_ path: String) -> (count: Int, mb: Int) {
            let mbs = LiveService.pids(executable: path).compactMap(LiveService.footprintMB)
            return (mbs.count, mbs.reduce(0, +))
        }
        let service = total(LiveService.servicePath)
        let tts = total(LiveService.workerPath)
        let llm = total(LiveService.llmWorkerPath)
        lock.withLock {
            report.samples += 1
            if tts.count > 0 && llm.count > 0 { report.overlaps += 1 }
            report.sawTts = report.sawTts || tts.count > 0
            report.sawLlm = report.sawLlm || llm.count > 0
            report.peakTotalMB = max(report.peakTotalMB, service.mb + tts.mb + llm.mb)
            report.peakServiceMB = max(report.peakServiceMB, service.mb)
            report.peakTtsMB = max(report.peakTtsMB, tts.mb)
            report.peakLlmMB = max(report.peakLlmMB, llm.mb)
        }
    }
}

extension Result {
    var failureValue: Failure? { if case .failure(let error) = self { error } else { nil } }
}

// MARK: - 测试

final class LlmServiceIntegrationTests: XCTestCase {
    private var modelsRoot = ""

    override func setUp() async throws {
        modelsRoot = try LiveService.requireModels()
        for id in LlmModelID.allCases {
            let repo = "models--" + id.huggingFaceRepo.replacingOccurrences(of: "/", with: "--")
            guard FileManager.default.fileExists(atPath: "\(modelsRoot)/\(repo)/snapshots") else {
                throw XCTSkip("模型目录缺少 \(id.huggingFaceRepo)（先运行 scripts/localize-models.sh llm-4b llm-1.7b）")
            }
        }
        await LiveService.killLeftovers()
        await LiveService.killLlmLeftovers()
    }

    override func tearDown() async throws {
        await LiveService.killLeftovers()
        await LiveService.killLlmLeftovers()
    }

    /// 4B 与 1.7B 各跑一次 zh-01（25 句）：输出按 schema 可解析，句数被锁定。
    func testFourBAndOnePointSevenBFollowSchema() async throws {
        let fixture = try CastingFixture.load("zh-01")
        let client = LiveService.makeClient(modelsRoot: modelsRoot, limit: MemoryLimitBox(16384))
        for model in [LlmModelID.qwen3_4B, .qwen3_1_7B] {
            let clock = ContinuousClock()
            var output: LlmOutput?
            let elapsed = try await clock.measure { output = try await client.completeJSON(fixture.request(model: model)) }
            let result = try XCTUnwrap(output)
            XCTAssertEqual(result.metadata.modelID, model)
            let (segments, characters) = try fixture.check(result.text)
            let meta = result.metadata
            print(String(format: "M2-METRIC llm=%@ fixture=%@ wall=%.2fs gen=%.2fs prompt=%d out=%d tok/s=%.1f peak=%dMB segments=%d characters=%d",
                         model.rawValue, fixture.id, LiveService.seconds(elapsed), meta.generationSeconds,
                         meta.promptTokens, meta.outputTokens, Double(meta.outputTokens) / max(meta.generationSeconds, 0.001),
                         meta.workerPeakMemoryMB, segments, characters))
        }
    }

    /// 取消要让生成真正停下：取消很快返回、工作进程没被杀，下一个请求马上在同一进程上开始。
    func testCancelStopsGenerationAndWorkerStaysUsable() async throws {
        let fixture = try CastingFixture.load("zh-01")
        let client = LiveService.makeClient(modelsRoot: modelsRoot, limit: MemoryLimitBox(LiveService.smallTierMB))
        _ = try await client.completeJSON(fixture.request(model: nil))   // 预热：加载完模型
        let warm = try await client.status()
        let pid = try XCTUnwrap(warm.llmWorker?.pid)

        let task = Task { try await client.completeJSON(fixture.request(model: nil)) }
        try await Task.sleep(for: .milliseconds(800))
        let clock = ContinuousClock()
        let start = clock.now
        task.cancel()
        let result = await task.result
        let cancelElapsed = clock.now - start
        if case .success = result { XCTFail("应被取消") }
        XCTAssertEqual((result.failureValue as? InferenceError)?.kind, .cancelled)

        var output: LlmOutput?
        let nextWall = try await clock.measure { output = try await client.completeJSON(fixture.request(model: nil)) }
        let next = try XCTUnwrap(output)
        _ = try fixture.check(next.text)
        let after = try await client.status()
        XCTAssertEqual(after.llmWorker?.pid, pid, "工作进程不应被杀掉重启")
        let overhead = LiveService.seconds(nextWall) - next.metadata.generationSeconds
        print(String(format: "M2-METRIC llm cancel returned in %.0fms, next request wall=%.2fs gen=%.2fs",
                     LiveService.seconds(cancelElapsed) * 1000, LiveService.seconds(nextWall),
                     next.metadata.generationSeconds))
        XCTAssertLessThan(cancelElapsed, .milliseconds(500))
        // 下一个请求不用等被取消的那次跑完：墙钟接近它自己的生成时间
        XCTAssertLessThan(overhead, 0.5)
    }

    /// 8 GB 档位（4096 MB）：LLM → TTS → LLM 交替，两类工作进程从未同时存在，合计峰值 ≤ 6 GB。
    func testEightGigabyteTierAlternatesWithoutOverlap() async throws {
        let fixture = try CastingFixture.load("zh-01")
        let sentence = try XCTUnwrap(LiveService.sentences().first { $0.id == "zh-narr-1" })
        let client = LiveService.makeClient(modelsRoot: modelsRoot, limit: MemoryLimitBox(LiveService.smallTierMB))
        let status = try await client.status()
        XCTAssertEqual(status.llmModelID, .qwen3_1_7B)
        XCTAssertEqual(status.modelID, .qwen3CustomVoice0_6B)

        let sampler = ProcessSampler()
        sampler.start()
        let clock = ContinuousClock()
        var steps: [String] = []
        let first = try await client.completeJSON(fixture.request(model: nil))
        _ = try fixture.check(first.text)
        steps.append(String(format: "llm gen=%.2fs", first.metadata.generationSeconds))
        let afterLlm = try await client.status()
        XCTAssertNotNil(afterLlm.llmWorker)
        XCTAssertTrue(afterLlm.workers.isEmpty, "LLM 运行时不应有 TTS 工作进程")

        var tts: SynthesisOutput?
        let ttsWall = try await clock.measure { tts = try await client.synthesize(sentence.request()) }
        XCTAssertFalse(try XCTUnwrap(tts).pcm.isEmpty)
        steps.append(String(format: "tts wall=%.2fs", LiveService.seconds(ttsWall)))
        let afterTts = try await client.status()
        XCTAssertNil(afterTts.llmWorker, "TTS 运行时 LLM 工作进程应已卸载")
        XCTAssertEqual(afterTts.workers.count, 1)

        var second: LlmOutput?
        let llmWall = try await clock.measure { second = try await client.completeJSON(fixture.request(model: nil)) }
        _ = try fixture.check(try XCTUnwrap(second).text)
        steps.append(String(format: "llm(含重新加载) wall=%.2fs", LiveService.seconds(llmWall)))
        let afterSecond = try await client.status()
        XCTAssertTrue(afterSecond.workers.isEmpty, "第二次 LLM 前应已卸载 TTS")

        let report = sampler.stop()
        print("M2-INFO 8GB 档位步骤：\(steps.joined(separator: "；"))")
        print("M2-METRIC 8GB tier samples=\(report.samples) overlaps=\(report.overlaps) peakTotal=\(report.peakTotalMB)MB "
              + "service=\(report.peakServiceMB)MB tts=\(report.peakTtsMB)MB llm=\(report.peakLlmMB)MB")
        XCTAssertTrue(report.sawTts && report.sawLlm, "采样应看到两类工作进程")
        XCTAssertEqual(report.overlaps, 0, "LLM 与 TTS 工作进程不应同时存在")
        XCTAssertLessThanOrEqual(report.peakTotalMB, 6144)
    }
}
