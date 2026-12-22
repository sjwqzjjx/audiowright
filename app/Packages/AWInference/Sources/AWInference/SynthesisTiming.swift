// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

/// 每种模型、语言独立估算。以派发为共同起点，首块不能延长整句期限。
/// 估计按“单通道独占”换算：样本除以当时的忙碌通道数，派发时再乘回当前忙碌通道数，
/// 空闲时学到的快速度不会在多通道争用时把长句误判为超时。超时后整体放宽（翻倍，有上限），
/// 之后每次成功再慢慢收回。
struct SynthesisTiming {
    struct Attempt {
        let start: ContinuousClock.Instant
        let firstDeadline: ContinuousClock.Instant
        let endDeadline: ContinuousClock.Instant
        var firstAudio: ContinuousClock.Instant?
        /// 派发时的忙碌通道数（含这一句），样本按它换算回单通道。
        var contention: Int = 1
    }

    /// 超时后放宽倍数的上限。
    static let maxSlack = 8.0
    /// 两次放宽之间至少隔这么久（同一拍、同一次变慢里的多路超时只算一次）。
    static let relaxCooldown: Duration = .seconds(10)
    /// 争用系数的上限：通道再多也按这么多算，免得期限被放到没有意义。
    static let maxContention = 4

    // 冷启动留出首次编译余量。成功样本按 1/4 权重平滑，限制单次异常值的影响。
    private var firstSeconds = 6.0
    private var secondsPerCharacter = 0.45
    /// 超时放宽倍数：超时一次 ×2（不超过 `maxSlack`），成功一次 ×0.8（不低于 1）。
    private(set) var slack = 1.0
    /// 上次放宽的时刻。
    private var lastRelaxed: ContinuousClock.Instant?

    func attempt(at start: ContinuousClock.Instant, length: Int, firstLimit: Duration, limit: Duration,
                 busyLanes: Int = 1) -> Attempt {
        let count = Double(length)
        let lanes = Self.clampLanes(busyLanes)
        let factor = Double(lanes) * slack
        let first = min(firstLimit, .seconds(max(10, 5 + 3 * firstSeconds * factor + count * 0.025)))
        let total = min(limit, .seconds(max(30, 15 + 3 * factor * (firstSeconds + count * secondsPerCharacter))))
        return Attempt(start: start, firstDeadline: start + min(first, total), endDeadline: start + total,
                       contention: lanes)
    }

    mutating func record(_ attempt: Attempt, length: Int, end: ContinuousClock.Instant) {
        guard let first = attempt.firstAudio, end > attempt.start, first <= end else { return }
        let lanes = Double(Self.clampLanes(attempt.contention))
        slack = max(1, slack * 0.8)
        let latency = (first - attempt.start) / .seconds(1) / lanes
        firstSeconds += (min(20, latency) - firstSeconds) / 4
        // 极短句经常只有一块，不能用它推算长句速度。
        guard length >= 8, end > first else { return }
        let rate = (end - first) / .seconds(1) / Double(length) / lanes
        secondsPerCharacter += (min(2, max(0.02, rate)) - secondsPerCharacter) / 4
    }

    /// 这一句超时了：估计偏乐观（降频、争用、长句），下一次放宽期限。
    /// 同一次变慢常让几路在同一拍里一起超时：冷却期内只放宽一次，免得倍数连乘一下子到上限、
    /// 之后卡住的进程要更久才被发现。
    mutating func recordTimeout(at instant: ContinuousClock.Instant) {
        if let last = lastRelaxed, instant - last < Self.relaxCooldown { return }
        lastRelaxed = instant
        slack = min(Self.maxSlack, slack * 2)
    }

    private static func clampLanes(_ lanes: Int) -> Int {
        min(maxContention, max(1, lanes))
    }
}
