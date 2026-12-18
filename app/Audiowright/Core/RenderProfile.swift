// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWInference
import AWInferenceProtocol

/// 渲染器用的档位：按推理设置（内存上限、最多同时合成）算出的首选模型和通道数。
/// 首选模型 id 进渲染缓存键；服务实际回退到别的模型时不影响这里。
struct RenderProfile: Equatable, Sendable {
    let modelID: ModelID
    let lanes: Int

    static func make(config: ServiceConfig) -> RenderProfile {
        let plan = MemoryBudget.plan(limitMB: config.memoryLimitMB, requested: nil, maxLanes: config.maxLanes)
        return RenderProfile(modelID: plan.modelID, lanes: plan.lanes)
    }

    /// “Qwen3-TTS 1.7B”
    var modelName: String {
        switch modelID {
        case .qwen3CustomVoice0_6B: "Qwen3-TTS 0.6B"
        case .qwen3CustomVoice1_7B: "Qwen3-TTS 1.7B"
        }
    }

    /// “Qwen3-TTS 1.7B × 2 条通道”
    var summary: String { "\(modelName) × \(lanes) 条通道" }
}
