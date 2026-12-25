// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 队列的一个标签页：每章一行（章名、所属卷、已合成 / 总数、状态、取消），滚到底时要下一页。
struct QueueChapterList: View {
    @Environment(\.palette) private var p
    let chapters: [QueuedChapter]
    let hasMore: Bool
    let rendering: Set<Int64>
    var waitingText = "排队中"
    let loadMore: () -> Void
    let cancel: (Int64) -> Void

    private static let space = "queue-list"
    private static let maxHeight: CGFloat = 300

    /// 按实际位置判断有没有滚到底：LazyVStack 会提前创建屏幕外的行，onAppear 不代表看得见。
    private var bottomProbe: some View {
        GeometryReader { geo in
            let visible = geo.frame(in: .named(Self.space)).minY < Self.maxHeight
            Color.clear.onChange(of: visible, initial: true) { if visible { loadMore() } }
        }
    }

    var body: some View {
        ScrollView {
            // 只建看得见的行
            LazyVStack(spacing: 0) {
                ForEach(chapters, id: \.chapterId) {
                    QueueChapterRow(chapter: $0, rendering: rendering.contains($0.chapterId),
                                    waitingText: waitingText, cancel: cancel)
                }
                if hasMore {
                    Text("正在加载…").font(.system(size: 12)).foregroundStyle(p.text3)
                        .frame(maxWidth: .infinity).frame(height: 34)
                        .background(bottomProbe)
                        // 每加载一页换一个标识：仍在可见范围内时会再触发一次
                        .id("more-\(chapters.count)")
                }
            }
        }
        .coordinateSpace(name: Self.space)
        .frame(maxHeight: Self.maxHeight)
        .background(RoundedRectangle(cornerRadius: 10).fill(p.card))
        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(p.line))
        .clipShape(RoundedRectangle(cornerRadius: 10))
    }
}

private struct QueueChapterRow: View {
    @Environment(\.palette) private var p
    let chapter: QueuedChapter
    let rendering: Bool
    let waitingText: String
    let cancel: (Int64) -> Void

    var body: some View {
        HStack(spacing: 10) {
            icon.frame(width: 20)
            Text(chapter.title).font(.system(size: 12.5)).lineLimit(1)
            if let volume = chapter.volumeTitle {
                Text(volume).font(.system(size: 11.5)).foregroundStyle(p.text3).lineLimit(1)
            }
            Spacer()
            Text("\(chapter.ready) / \(chapter.total)").font(.system(size: 12).monospacedDigit()).foregroundStyle(p.text2)
            Text(stateText).font(.system(size: 12, weight: .medium)).foregroundStyle(stateColor).frame(width: 60, alignment: .leading)
            Button("取消") { cancel(chapter.chapterId) }
                .buttonStyle(GhostButtonStyle(height: 24)).disabled(chapter.state != .queued)
                .opacity(chapter.state == .queued ? 1 : 0)
        }
        .padding(.horizontal, 14).frame(height: 34)
    }

    @ViewBuilder private var icon: some View {
        switch chapter.state {
        case .queued where rendering: SpinningIcon(size: 13, tint: p.amber)
        case .queued: AWIcon("status-pending", size: 13).foregroundStyle(p.amber)
        case .done: AWIcon("status-done", size: 14).foregroundStyle(p.green)
        case .cancelled: AWIcon("status-pending", size: 13).foregroundStyle(p.text3)
        }
    }

    private var stateText: String {
        switch chapter.state {
        case .queued: rendering ? "合成中" : waitingText
        case .done: "已完成"
        case .cancelled: "已取消"
        }
    }

    private var stateColor: Color {
        switch chapter.state {
        case .queued: p.amber
        case .done: p.green
        case .cancelled: p.text3
        }
    }
}
