// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Darwin
import XCTest
@testable import HostApp

/// 用 0.6B CustomVoice 模型（加载快）验证 XPC 推理服务。
final class XpcTests: XCTestCase {
    static let repoRoot = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent().deletingLastPathComponent()
        .deletingLastPathComponent().deletingLastPathComponent()

    /// 模型路径优先读环境变量（xcodebuild 用 TEST_RUNNER_AW_TTS_MODEL_DIR 传入）：
    /// 测试宿主是 HostApp，它第一次访问外置盘会被 macOS 的“可移除宗卷”授权拦住，
    /// 在这里扫描外置盘会一直卡到用户点“允许”。
    static let modelDir: String = {
        if let dir = ProcessInfo.processInfo.environment["AW_TTS_MODEL_DIR"], !dir.isEmpty { return dir }
        let p = Process()
        p.executableURL = repoRoot.appendingPathComponent("scripts/fetch-models.sh")
        p.arguments = ["--path", "tts-0.6b-custom"]
        let pipe = Pipe()
        p.standardOutput = pipe
        try? p.run()
        p.waitUntilExit()
        let out = String(data: pipe.fileHandleForReading.readDataToEndOfFile(), encoding: .utf8) ?? ""
        return out.trimmingCharacters(in: .whitespacesAndNewlines)
    }()

    let text = "夜色渐深，他推开了那扇旧木门。"
    let voice = "Vivian, calm narrator"

    func makeClient() throws -> InferenceClient {
        XCTAssertFalse(Self.modelDir.isEmpty, "找不到 tts-0.6b-custom 模型")
        return InferenceClient(modelDir: Self.modelDir)
    }

    func testSynthesizeThroughXpc() async throws {
        let client = try makeClient()
        let audio = try await client.synthesize(text: text, voice: voice)
        XCTAssertEqual(audio.sampleRate, 24_000)
        XCTAssertGreaterThan(audio.samples.count, 24_000 / 2)
    }

    func testServiceCrashIsRecovered() async throws {
        let client = try makeClient()
        _ = try await client.synthesize(text: text, voice: voice)
        let pid = try XCTUnwrap(servicePID(), "找不到 InferenceService 进程")
        XCTAssertEqual(kill(pid, SIGKILL), 0)
        try await Task.sleep(for: .milliseconds(300))
        let audio = try await client.synthesize(text: text, voice: voice)
        XCTAssertGreaterThan(audio.samples.count, 24_000 / 2)
        let newPID = try XCTUnwrap(servicePID())
        XCTAssertNotEqual(newPID, pid, "服务应该被重新拉起")
    }

    /// 请求进行中服务被杀：这次请求应当收到连接中断、自动重试一次并成功（不是空闲时被杀、下一次请求顺带拉起）。
    func testKillDuringRequestIsRetried() async throws {
        let client = try makeClient()
        _ = try await client.echoSilence(seconds: 1) // 先拉起服务，拿到 PID
        let pid = try XCTUnwrap(servicePID(), "找不到 InferenceService 进程")
        async let audio = client.slowEcho(milliseconds: 2_000)
        try await Task.sleep(for: .milliseconds(500))
        XCTAssertEqual(kill(pid, SIGKILL), 0)
        let result = try await audio
        XCTAssertEqual(result.samples.count, 24_000, "重试后应当拿到完整结果")
        XCTAssertEqual(client.retryCount, 1, "应当恰好重试一次")
        XCTAssertNotEqual(servicePID(), pid, "服务应该被重新拉起")
    }

    func testModelStaysLoadedBetweenCalls() async throws {
        let client = try makeClient()
        // 先确保服务是全新的进程
        if let pid = servicePID() { kill(pid, SIGKILL); try await Task.sleep(for: .milliseconds(300)) }
        let first = ContinuousClock.now
        _ = try await client.synthesize(text: text, voice: voice)
        let firstElapsed = ContinuousClock.now - first
        let second = ContinuousClock.now
        _ = try await client.synthesize(text: text, voice: voice)
        let secondElapsed = ContinuousClock.now - second
        print("M0-METRIC xpc first=\(firstElapsed) second=\(secondElapsed)")
        // 0.6B 模型加载不到 1 秒，和推理时间同一量级，不能靠计时判断；直接问服务加载过几次
        let loads = try await client.modelLoadCount()
        XCTAssertEqual(loads, 1, "两次合成应该复用同一个已加载的模型")
    }

    func testHostMemoryUnaffected() async throws {
        let client = try makeClient()
        let before = physFootprint()
        let audio = try await client.synthesize(text: text, voice: voice)
        let after = physFootprint()
        let growthMB = Double(after) / 1_048_576 - Double(before) / 1_048_576
        XCTAssertGreaterThan(audio.samples.count, 0)
        print("M0-METRIC host_growth_mb=\(growthMB) service=\(serviceFootprint())")
        XCTAssertLessThan(growthMB, 200)
    }

    /// 8 GB 档位的内存门槛：240 字长句合成后，服务进程峰值不超过 4 GB（M1 小块流式解码）。
    func testLongSentencePeakMemoryUnder4GB() async throws {
        let client = try makeClient()
        let fixtures = Self.repoRoot.appendingPathComponent("scripts/fixtures/tts-sentences.json")
        let items = try JSONSerialization.jsonObject(with: Data(contentsOf: fixtures)) as? [[String: Any]] ?? []
        let long = try XCTUnwrap(items.first { $0["id"] as? String == "zh-long" }?["text"] as? String)
        let audio = try await client.synthesize(text: long, voice: voice)
        let peak = try await client.servicePeakMemoryMB()
        print("M1-METRIC service_peak_mb=\(peak) audio_s=\(audio.samples.count / max(audio.sampleRate, 1))")
        XCTAssertGreaterThan(audio.samples.count, 30 * audio.sampleRate, "240 字应合成出 30 秒以上的音频")
        XCTAssertLessThanOrEqual(peak, 4096)
    }

    /// 10 秒音频跨 XPC 传输的耗时（服务端只回传缓存的音频，不推理）。
    func testTenSecondTransferIsFast() async throws {
        let client = try makeClient()
        let start = ContinuousClock.now
        let audio = try await client.echoSilence(seconds: 10)
        let elapsed = ContinuousClock.now - start
        print("M0-METRIC xpc_transfer_10s=\(elapsed)")
        XCTAssertEqual(audio.samples.count, 240_000)
        XCTAssertLessThan(elapsed, .milliseconds(100))
    }

    private func servicePID() -> pid_t? {
        let p = Process()
        p.executableURL = URL(fileURLWithPath: "/usr/bin/pgrep")
        p.arguments = ["-x", "InferenceService"]
        let pipe = Pipe()
        p.standardOutput = pipe
        try? p.run()
        p.waitUntilExit()
        let out = String(data: pipe.fileHandleForReading.readDataToEndOfFile(), encoding: .utf8) ?? ""
        return out.split(separator: "\n").first.flatMap { pid_t($0) }
    }

    /// 服务进程的内存占用（footprint 命令的汇总行）。
    private func serviceFootprint() -> String {
        guard let pid = servicePID() else { return "无进程" }
        let p = Process()
        p.executableURL = URL(fileURLWithPath: "/usr/bin/footprint")
        p.arguments = ["\(pid)"]
        let pipe = Pipe()
        p.standardOutput = pipe
        try? p.run()
        p.waitUntilExit()
        let out = String(data: pipe.fileHandleForReading.readDataToEndOfFile(), encoding: .utf8) ?? ""
        return out.split(separator: "\n").first { $0.contains("Footprint") }.map(String.init) ?? out.prefix(200).description
    }

    private func physFootprint() -> UInt64 {
        var info = task_vm_info_data_t()
        var count = mach_msg_type_number_t(MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<natural_t>.size)
        let r = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), $0, &count)
            }
        }
        return r == KERN_SUCCESS ? info.phys_footprint : 0
    }
}
