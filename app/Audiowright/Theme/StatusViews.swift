// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 章 / 卷的合成进度：全部就绪 ✓、有失败（红色计数）、合成中百分比、未开始。
struct ChapterStatusView: View {
    @Environment(\.palette) private var p
    let status: RenderStatus?

    var body: some View {
        if let s = status, s.total > 0 {
            if s.failed > 0 {
                HStack(spacing: 5) {
                    Text("\(s.failed)").font(.system(size: 10.5, weight: .bold)).foregroundStyle(p.red)
                        .padding(.horizontal, 5).padding(.vertical, 1)
                        .background(Capsule().fill(p.red.opacity(0.14)))
                    AWIcon("status-needs-review", size: 15).foregroundStyle(p.amber)
                }
                .help("\(s.failed) 句合成失败")
            } else if s.ready >= s.total {
                AWIcon("status-done", size: 15).foregroundStyle(p.green).help("已全部合成")
            } else if s.ready > 0 || s.rendering > 0 {
                HStack(spacing: 6) {
                    Text("\(Int(Double(s.ready) / Double(s.total) * 100))%")
                        .font(.system(size: 11.5, weight: .semibold).monospacedDigit())
                        .foregroundStyle(p.amber)
                    if s.rendering > 0 { SpinningIcon(size: 14).foregroundStyle(p.amber) }
                }
            } else {
                AWIcon("status-pending", size: 14).foregroundStyle(p.text3).help("未开始")
            }
        } else {
            AWIcon("status-pending", size: 14).foregroundStyle(p.text3)
        }
    }
}

/// 句子状态图标（编辑器与检查器共用）。
struct SegmentStatusIcon: View {
    @Environment(\.palette) private var p
    let status: SegmentStatus

    var body: some View {
        switch status {
        case .ready: AWIcon("status-done", size: 16).foregroundStyle(p.green).help("已合成")
        case .rendering: SpinningIcon(size: 16).foregroundStyle(p.amber).help("合成中")
        case .pending: AWIcon("status-pending", size: 15).foregroundStyle(p.text3).help("未开始")
        case .failed: AWIcon("status-failed", size: 16).foregroundStyle(p.red).help("合成失败")
        case .stale: AWIcon("status-needs-review", size: 16).foregroundStyle(p.amber).help("内容改过，等待重新合成")
        }
    }
}
