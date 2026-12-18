// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWInferenceProtocol

/// 一次内存预算的结果：用哪个模型、开几条通道。
public struct LanePlan: Sendable, Equatable {
    public var modelID: ModelID
    public var lanes: Int

    public init(modelID: ModelID, lanes: Int) {
        self.modelID = modelID
        self.lanes = lanes
    }
}

public enum MemoryBudget {
    public static let maxLanes = 4

    /// 每条通道（一个工作进程）的估算峰值，单位 MB。
    public static func estimatedPeakMB(_ id: ModelID) -> Int {
        switch id {
        case .qwen3CustomVoice0_6B: 3600
        case .qwen3CustomVoice1_7B: 4600
        }
    }

    /// 通道数 = max(1, min(上限, 预算 / 估算峰值))。
    public static func lanes(limitMB: Int, for id: ModelID) -> Int {
        let floored = max(limitMB, InferenceSettings.minimumMemoryLimitMB)
        return max(1, min(maxLanes, floored / estimatedPeakMB(id)))
    }

    /// 自动选择（requested 为 nil）：够 1.7B 就用 1.7B，否则 0.6B × 1。
    public static func plan(limitMB: Int, requested: ModelID?) -> LanePlan {
        let floored = max(limitMB, InferenceSettings.minimumMemoryLimitMB)
        if let requested {
            return LanePlan(modelID: requested, lanes: lanes(limitMB: floored, for: requested))
        }
        if floored >= estimatedPeakMB(.qwen3CustomVoice1_7B) {
            return LanePlan(modelID: .qwen3CustomVoice1_7B, lanes: lanes(limitMB: floored, for: .qwen3CustomVoice1_7B))
        }
        return LanePlan(modelID: .qwen3CustomVoice0_6B, lanes: 1)
    }
}
