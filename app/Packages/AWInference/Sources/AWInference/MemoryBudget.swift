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
    /// 硬上限与默认值；实际通道数还受用户设置的 maxLanes 和内存预算约束。
    public static let hardMaxLanes = InferenceSettings.hardMaxLanes
    public static let defaultMaxLanes = InferenceSettings.defaultMaxLanes

    /// 每条通道（一个工作进程）的估算峰值，单位 MB。
    public static func estimatedPeakMB(_ id: ModelID) -> Int {
        switch id {
        case .qwen3CustomVoice0_6B: 3600
        case .qwen3CustomVoice1_7B: 4600
        }
    }

    /// 通道数 = max(1, min(上限, 预算 / 估算峰值))。
    public static func lanes(limitMB: Int, for id: ModelID, maxLanes: Int = defaultMaxLanes) -> Int {
        let floored = max(limitMB, InferenceSettings.minimumMemoryLimitMB)
        let cap = min(max(maxLanes, 1), hardMaxLanes)
        return max(1, min(cap, floored / estimatedPeakMB(id)))
    }

    /// 自动选择（requested 为 nil）：够 1.7B 就用 1.7B，否则 0.6B × 1。
    public static func plan(limitMB: Int, requested: ModelID?, maxLanes: Int = defaultMaxLanes) -> LanePlan {
        let floored = max(limitMB, InferenceSettings.minimumMemoryLimitMB)
        if let requested {
            return LanePlan(modelID: requested, lanes: lanes(limitMB: floored, for: requested, maxLanes: maxLanes))
        }
        if floored >= estimatedPeakMB(.qwen3CustomVoice1_7B) {
            return LanePlan(modelID: .qwen3CustomVoice1_7B, lanes: lanes(limitMB: floored, for: .qwen3CustomVoice1_7B, maxLanes: maxLanes))
        }
        return LanePlan(modelID: .qwen3CustomVoice0_6B, lanes: 1)
    }
}

// MARK: - 本机 LLM

extension MemoryBudget {
    /// LLM 工作进程的估算峰值（MB，设计 §5）。
    public static func estimatedPeakMB(_ id: LlmModelID) -> Int {
        switch id {
        case .qwen3_4B: 3300
        case .qwen3_1_7B: 2300
        }
    }

    /// 4B 只在能与一条 0.6B TTS 通道共存时才选（3300 + 3600 = 6900）；否则 1.7B。
    /// 16 GB 机器默认上限 8192 → 4B；8 GB 机器 4096 → 1.7B。
    public static let llm4BThresholdMB = estimatedPeakMB(LlmModelID.qwen3_4B) + estimatedPeakMB(ModelID.qwen3CustomVoice0_6B)

    public static func llmPlan(limitMB: Int) -> LlmModelID {
        limitMB >= llm4BThresholdMB ? .qwen3_4B : .qwen3_1_7B
    }
}
