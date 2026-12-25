// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

/// 队列面板里排队的章该显示什么：正在合成、排队，还是停着没动。
enum QueueActivity {
    /// 正在合成的章。两句之间的空隙库里没有“合成中”的句子，这时算在最先会做的那章上（当前章优先，其次队首）。
    static func rendering(state: RenderController.State?, active: Set<Int64>, queued: [Int64],
                          selected: Int64?) -> Set<Int64> {
        guard state == .running else { return [] }
        guard active.isEmpty else { return active }
        if let selected, queued.contains(selected) { return [selected] }
        return queued.first.map { [$0] } ?? []
    }

    /// 没在合成的排队章的状态文字。
    static func waitingText(_ state: RenderController.State?) -> String {
        switch state {
        case .running, .idle: "排队中"
        case .paused: "已暂停"
        case .engineUnavailable, .storageUnavailable, .stopped, nil: "等待重试"
        }
    }
}
