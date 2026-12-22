// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 检查器“渲染”分区里的按章试听：每章抽几句优先合成，一章一章播。
struct PreviewControls: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let store: ProjectStore

    private var blocked: String? { PreviewPlayer.blockedReason(model.renderer) }

    var body: some View {
        let preview = model.preview
        if preview.isActive, let index = preview.chapterIndex {
            let chapter = preview.plan[index]
            let title = store.chapters.first { $0.id == chapter.chapterId }?.displayTitle ?? ""
            VStack(alignment: .leading, spacing: 6) {
                Text("试听：\(title) · 第 \(preview.segmentIndex + 1) / \(chapter.segmentIds.count) 句（\(index + 1) / \(preview.plan.count) 章）\(preview.isWaiting ? " · 等待合成…" : "")")
                    .font(.system(size: 12)).foregroundStyle(p.text2).lineLimit(2)
                if let skipped = preview.castingSkipNotice {
                    Text(skipped).font(.system(size: 11.5)).foregroundStyle(p.text3)
                }
                HStack(spacing: 6) {
                    Button { preview.skipChapter() } label: { Text("下一章").frame(maxWidth: .infinity) }
                        .buttonStyle(GhostButtonStyle(height: 28))
                    Button { preview.stop() } label: { Text("停止试听").frame(maxWidth: .infinity) }
                        .buttonStyle(GhostButtonStyle(height: 28))
                }
            }
        } else {
            Button {
                guard let renderer = model.renderer else { return }
                Task { await preview.start(store: store, renderer: renderer) }
            } label: { Text("按章试听").frame(maxWidth: .infinity) }
                .buttonStyle(GhostButtonStyle(height: 28)).disabled(blocked != nil)
                .help(blocked ?? "每章先合成几句（开头旁白和主要角色各一句），一章一章播，先听听声音搭配")
            if let blocked { Text(blocked).font(.system(size: 11.5)).foregroundStyle(p.text3) }
            if blocked == nil, let error = preview.error { Text(error).font(.system(size: 11.5)).foregroundStyle(p.text3) }
            if blocked == nil, let skipped = preview.castingSkipNotice {
                Text(skipped).font(.system(size: 11.5)).foregroundStyle(p.text3)
            }
        }
    }
}
