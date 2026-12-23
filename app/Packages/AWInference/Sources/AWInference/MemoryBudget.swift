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

    /// 从服务总额中一次性扣除，供播放缓冲和混音使用。4096 MB 档仍能运行一条小模型通道。
    public static let playbackReserveMB = 256

    public static func generationLimitMB(_ limitMB: Int) -> Int {
        max(limitMB, InferenceSettings.minimumMemoryLimitMB) - playbackReserveMB
    }

    /// 按设计 §6.2 的流式解码峰值估算，单位 MB。克隆包含参考音频预热。
    public static func estimatedPeakMB(_ id: ModelID) -> Int {
        switch id {
        case .qwen3CustomVoice0_6B, .base06B: 3600
        case .qwen3CustomVoice1_7B: 4600
        case .base17B: 4800
        case .voiceDesign17B: 3840
        }
    }

    /// 单进程也放不下时返回 0，调度者在入队前明确报错。
    public static func lanes(limitMB: Int, for id: ModelID, maxLanes: Int = defaultMaxLanes) -> Int {
        let cap = InferenceSettings.effectiveMaxLanes(userValue: maxLanes)
        return min(cap, generationLimitMB(limitMB) / estimatedPeakMB(id))
    }

    public static func plan(limitMB: Int, requested: ModelID?, maxLanes: Int = defaultMaxLanes) -> LanePlan {
        let large = ModelID.qwen3CustomVoice1_7B
        let model = requested ?? (generationLimitMB(limitMB) >= estimatedPeakMB(large) ? large : .qwen3CustomVoice0_6B)
        return LanePlan(modelID: model, lanes: lanes(limitMB: limitMB, for: model, maxLanes: maxLanes))
    }
}

extension MemoryBudget {
    /// 按单进程流式测量留余量。ACE 的语言模型与合成阶段串行，两者共用一份额度。
    public static func generationPeakMB(_ mode: GenerationMode) -> Int {
        mode == .music ? 4800 : 9728
    }

    /// 录音克隆时 App 直接启动的进程：VAD 加降噪，与语音识别先后运行，共用一份额度。
    public static let voicePreparationPeakMB = 2048

    public static func generationBlockReason(_ mode: GenerationMode, limitMB: Int,
                                             physicalMemoryBytes: UInt64) -> String? {
        if mode == .soundEffect && physicalMemoryBytes < 16 * 1_073_741_824 {
            return "本机音效生成需要至少 16 GB 内存。可改用素材库或导入音频。"
        }
        let needed = generationPeakMB(mode) + playbackReserveMB
        if limitMB < needed {
            return "当前预算为 \(limitMB) MB，\(mode.model) 至少需 \(needed) MB（含播放预留）。可改用素材库或导入音频。"
        }
        return nil
    }
}
