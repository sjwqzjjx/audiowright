// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// 播放测试的公共工具：音调引擎（按文字长度出不同时长的正弦，可门控）、离线驱动播放器。

import AWCore
import CryptoKit
import Foundation
import XCTest
@testable import Audiowright

/// 每句返回 0.3 s + 每字 20 ms 的正弦（确定性）。`gate(after:)` 之后的请求等 `release()` 才返回。
final class ToneEngine: TtsEngine, @unchecked Sendable {
    private let lock = NSLock()
    private var allowed = Int.max
    private var served = 0
    private var waiters: [CheckedContinuation<Void, Never>] = []
    private var extraSeconds = 0.0
    private var failMarker: String?

    /// 文本含 marker 的句子合成失败（nil 取消）。
    func setFailMarker(_ marker: String?) { lock.withLock { failMarker = marker } }

    /// 之后的请求每句多出 seconds 秒（模拟“换一版”后时长变了）。
    func setExtra(seconds: Double) { lock.withLock { extraSeconds = seconds } }

    func gate(after count: Int) { lock.withLock { allowed = count } }

    /// 已收到的请求数（含被门控挡住的）。
    var servedCount: Int { lock.withLock { served } }

    func release() {
        let pending = lock.withLock { () -> [CheckedContinuation<Void, Never>] in
            allowed = .max
            defer { waiters = [] }
            return waiters
        }
        pending.forEach { $0.resume() }
    }

    func synthesize(req: TtsRequest) async throws -> TtsAudio {
        await withCheckedContinuation { (c: CheckedContinuation<Void, Never>) in
            let pass = lock.withLock { () -> Bool in
                served += 1
                if served <= allowed { return true }
                waiters.append(c)
                return false
            }
            if pass { c.resume() }
        }
        if let marker = lock.withLock({ failMarker }), req.text.contains(marker) {
            throw EngineError.Failed(message: "测试失败")
        }
        let extra = lock.withLock { extraSeconds }
        let frames = Int((0.3 + 0.02 * Double(req.text.count) + extra) * 24_000)
        let samples = (0..<frames).map { Float(0.2 * sin(Double($0) * 2 * .pi * 330 / 24_000)) }
        return TtsAudio(sampleRate: 24_000, modelId: "qwen3-tts-0.6b-customvoice-8bit",
                        pcmF32le: samples.withUnsafeBufferPointer { Data(buffer: $0) })
    }
}

/// 离线驱动：每步渲染 50 ms 输出，再 tick + 等在飞的拉取；记录当前句的变化序列。
@MainActor
struct OfflineDriver {
    let player: ChapterPlayer
    let output: AudioOutput
    private(set) var highlights: [Int64] = []

    init(player: ChapterPlayer, output: AudioOutput) {
        self.player = player
        self.output = output
    }

    /// 只走 n 步（不要求结束）。
    mutating func advance(_ n: Int) async throws {
        for _ in 0..<n { try await step() }
    }

    private mutating func step() async throws {
        if player.state == .playing { try output.renderOffline(frames: 1_200) }
        player.tick()
        await player.settle()
        if let id = player.currentSegmentID, highlights.last != id { highlights.append(id) }
    }

    /// 走 steps 步或直到 until 成立。
    mutating func run(steps: Int = 20_000, until done: (ChapterPlayer) -> Bool) async throws {
        for _ in 0..<steps {
            try await step()
            if done(player) { return }
            if player.state == .buffering { try await Task.sleep(for: .milliseconds(20)) }
        }
        XCTFail("离线播放没有在 \(steps) 步内结束，状态 \(player.state)")
    }
}

/// 记录播放器回调。
@MainActor
final class HookLog {
    var hints: [Int64] = []
    var changed: [Int64] = []
    var next: (Int64) -> Int64? = { _ in nil }
    /// 模拟渲染器不会合成某句（选角期间的台词）时给出的原因。
    var blocked: (Int64) -> String? = { _ in nil }

    var hooks: PlayerHooks {
        PlayerHooks(hint: { [weak self] in self?.hints.append($0) },
                    nextChapter: { [weak self] in self?.next($0) },
                    chapterChanged: { [weak self] in self?.changed.append($0) },
                    blockedReason: { [weak self] in self?.blocked($0) })
    }
}

/// 往项目里放一段正弦音并建一条音轨，返回素材文件（删掉它就是“缺素材”）。
@MainActor
enum TestSound {
    @discardableResult
    static func add(to store: ProjectStore, at segment: Int64, name: String) throws -> URL {
        // 名字参与频率，让每条素材的内容（指纹）不同。
        let hz = 300 + Double(name.unicodeScalars.reduce(0) { $0 + Int($1.value) } % 500)
        let pcm = (0..<48_000).flatMap { i -> [Float] in
            let value = Float(0.1 * sin(Double(i) * 2 * .pi * hz / 48_000))
            return [value, value]
        }
        let data = pcm.withUnsafeBytes { Data($0) }
        let hash = SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
        let dir = store.url.appendingPathComponent("sounds")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let file = dir.appendingPathComponent(hash + ".f32")
        try data.write(to: file)
        let settings = MixSettings(fingerprint: hash, name: name, kind: "music", frames: 48_000,
                                   rangeMode: "chapter", offsetMs: 0, durationMs: 5000, gainDb: -16, pan: 0,
                                   fadeInMs: 0, fadeOutMs: 0, looping: true, loopStart: 0, loopEnd: 0,
                                   crossfadeMs: 0, freeTail: false, muted: false, duckDb: 0, attackMs: 80,
                                   releaseMs: 400, lookaheadMs: 80, holdMs: 180)
        _ = try store.project.saveMixClip(revision: store.project.editStatus().revision, id: nil,
                                          first: segment, last: segment, settings: settings)
        return file
    }
}
