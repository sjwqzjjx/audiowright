// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWInferenceProtocol
import Foundation
import Observation

/// 本机引擎状态（侧栏底部、队列面板、设置）：问一次推理服务。
@Observable
@MainActor
final class EngineStatusStore {
    enum State: Equatable {
        case checking
        case ready(model: String, lanes: Int)
        case unavailable(String)
    }

    var state: State = .checking

    var isReady: Bool { if case .ready = state { true } else { false } }

    /// 侧栏右侧的短字：就绪 / 检查中 / 不可用
    var shortLabel: String {
        switch state {
        case .checking: "检查中"
        case .ready: "就绪"
        case .unavailable: "不可用"
        }
    }

    /// 悬停提示与队列面板里的说明。
    var summary: String {
        switch state {
        case .checking: "正在连接本机推理服务…"
        case let .ready(model, lanes): "\(model) · \(lanes) 条通道 · 本机 MLX 推理"
        case .unavailable(let why): "本机引擎不可用：\(why)"
        }
    }

    func refresh(client: InferenceClient) async {
        state = .checking
        do {
            let status = try await client.status()
            if status.configured, let model = status.modelID {
                state = .ready(model: Self.name(model), lanes: status.lanes)
            } else {
                state = .unavailable(status.degradedReason ?? "没有找到可用的模型，请在设置 → 存放位置里检查模型目录")
            }
        } catch {
            state = .unavailable(error.message)
        }
    }

    static func name(_ id: ModelID) -> String {
        switch id {
        case .qwen3CustomVoice0_6B: "Qwen3-TTS 0.6B"
        case .qwen3CustomVoice1_7B: "Qwen3-TTS 1.7B"
        case .base06B: "Qwen3-TTS Base 0.6B"
        case .base17B: "Qwen3-TTS Base 1.7B"
        case .voiceDesign17B: "Qwen3-TTS VoiceDesign 1.7B"
        }
    }
}
