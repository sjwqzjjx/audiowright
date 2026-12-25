// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 渲染队列抽屉：头部（当前章、总进度、预计剩余、暂停 / 继续、全部取消、收起）、引擎条、按卷汇总、底部提示。
struct QueuePanel: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p

    private var renderer: RenderController? { model.renderer }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            header
            engineStrip
            if let renderer, !renderer.volumeSummaries.isEmpty {
                QueueVolumeList(volumes: renderer.volumeSummaries, rendering: renderingChapters,
                                waitingText: QueueActivity.waitingText(renderer.state)) {
                    renderer.cancelChapter($0)
                }
            } else {
                Text(model.project == nil ? "没有打开的项目。" : "队列是空的。切换章节不会开始合成；右键章节选“渲染本章 / 整卷”，或者点“生成有声书”把全书排进队列。")
                    .font(.system(size: 12.5)).foregroundStyle(p.text3)
                    .frame(maxWidth: .infinity, minHeight: 80)
                    .background(RoundedRectangle(cornerRadius: 10).fill(p.card))
                    .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(p.line))
            }
            HStack {
                Text("按卷汇总 · 点卷名展开看章")
                Spacer()
                Text(footer)
            }
            .font(.system(size: 11.5)).foregroundStyle(p.text3)
        }
        .awCard(radius: 16, padding: 16)
        .shadow(color: .black.opacity(p.isDark ? 0.45 : 0.12), radius: 24, y: -4)
    }

    /// 正在合成的章；其余排队的章只显示静止图标。
    private var renderingChapters: Set<Int64> {
        guard let renderer, renderer.state == .running, let store = model.project else { return [] }
        return QueueActivity.rendering(
            state: renderer.state,
            active: Set(store.chapterStatus.lazy.filter { $0.value.rendering > 0 }.map(\.key)),
            queued: renderer.queue.lazy.filter { $0.state == .queued }.map(\.chapterId),
            selected: store.selectedChapterID)
    }

    private var footer: String {
        guard let renderer else { return "" }
        if renderer.state == .paused { return renderer.resumeBlockedReason ?? "已暂停 · 点“继续”接着合成" }
        if renderer.failed > 0 { return "\(renderer.failed) 句失败 · 在句子行上点“重试”，不影响其他句子" }
        return renderer.state == .running ? "后台合成中，仍可继续编辑" : ""
    }

    private var header: some View {
        HStack(spacing: 14) {
            AWIcon("render-queue", size: 20).foregroundStyle(p.glyph)
            Text("渲染队列").font(.system(size: 18, weight: .semibold))
            if let chapter = model.project?.selectedChapter {
                HStack(spacing: 6) {
                    if renderer?.state == .running { SpinningIcon(size: 13, tint: p.amber) }
                    Text(chapter.displayTitle).lineLimit(1)
                }
                .font(.system(size: 12, weight: .medium)).foregroundStyle(p.amber)
                .padding(.horizontal, 10).frame(height: 26)
                .background(Capsule().fill(p.amber.opacity(0.12)))
            }
            ProgressBar(value: renderer?.fraction ?? 0, tint: p.amber, height: 5).frame(maxWidth: 220)
            Text(Format.percent(renderer?.fraction ?? 0))
                .font(.system(size: 16, weight: .semibold).monospacedDigit()).foregroundStyle(p.amber)
            if let s = model.project?.bookStatus, s.estRemainingMs > 0 {
                Text("全书剩余\(Format.duration(ms: s.estRemainingMs))").font(.system(size: 12.5)).foregroundStyle(p.text2)
            }
            Spacer()
            if let renderer, renderer.needsRetry {
                Button(renderer.retryTitle) { Task { await model.retryRendering() } }
                    .buttonStyle(PrimaryButtonStyle()).help("推理服务或模型就绪后重新连接本机引擎")
            } else {
                let paused = renderer?.state == .paused
                Button(paused ? "继续" : "暂停") {
                    paused ? renderer?.resume() : renderer?.pause()
                }
                .buttonStyle(PrimaryButtonStyle())
                .disabled(renderer == nil || (paused && renderer?.resumeBlockedReason != nil))
                .help(paused ? renderer?.resumeBlockedReason ?? "接着合成" : "暂停合成")
            }
            Button("全部取消") { renderer?.cancelAll() }
                .buttonStyle(GhostButtonStyle()).disabled(renderer?.hasQueuedChapters != true)
                .help("清空队列；已合成的句子保留")
            Button("收起") { model.showQueue = false }.buttonStyle(GhostButtonStyle())
        }
    }

    private var engineStrip: some View {
        let profile = renderer?.profile ?? model.settings.renderProfile
        return HStack(spacing: 16) {
            label("local-engine", "本机引擎 · \(model.engine.shortLabel)")
            Hairline(vertical: true).frame(height: 16)
            Text(profile.modelName).font(.system(size: 13, weight: .semibold))
            Hairline(vertical: true).frame(height: 16)
            Text("\(profile.lanes) 条通道").font(.system(size: 12.5)).foregroundStyle(p.text2)
            if let state = renderer?.state, state.isUnavailable, let text = RenderText.state(state) {
                Text(text).font(.system(size: 12)).foregroundStyle(p.red).lineLimit(1)
            }
            Spacer()
            Button { model.showQueue = false; model.openSettings(.models) } label: {
                HStack(spacing: 5) { AWIcon("model-manager", size: 13); Text("模型设置") }
            }
            .buttonStyle(.plain).font(.system(size: 12, weight: .medium)).foregroundStyle(p.accent)
        }
        .padding(.horizontal, 14).frame(height: 40)
        .background(RoundedRectangle(cornerRadius: 10).fill(p.hover))
        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(p.line))
    }

    private func label(_ icon: String, _ text: String) -> some View {
        HStack(spacing: 6) {
            AWIcon(icon, size: 14).foregroundStyle(p.text2)
            Text(text).font(.system(size: 12.5).monospacedDigit()).foregroundStyle(p.text2)
        }
    }
}

/// 按卷汇总的列表：卷标题、进度；展开看章（章名、已合成 / 总数、状态、取消本章）。
struct QueueVolumeList: View {
    @Environment(\.palette) private var p
    let volumes: [VolumeQueueSummary]
    let rendering: Set<Int64>
    var waitingText = "排队中"
    let cancel: (Int64) -> Void
    @State private var expanded: Set<String> = []

    var body: some View {
        ScrollView {
            // 全书入队时有上千行：只建看得见的行
            LazyVStack(spacing: 0) {
                ForEach(volumes) { v in
                    if v.id != volumes.first?.id { Hairline() }
                    volumeRow(v)
                    if expanded.contains(v.id) {
                        ForEach(v.chapters, id: \.chapterId) {
                            QueueChapterRow(chapter: $0, rendering: rendering.contains($0.chapterId),
                                            waitingText: waitingText, cancel: cancel)
                        }
                    }
                }
            }
        }
        .frame(maxHeight: 300)
        .background(RoundedRectangle(cornerRadius: 10).fill(p.card))
        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(p.line))
        .clipShape(RoundedRectangle(cornerRadius: 10))
        .onAppear { if expanded.isEmpty, let first = volumes.first { expanded = [first.id] } }
    }

    private func volumeRow(_ v: VolumeQueueSummary) -> some View {
        Button { expanded = expanded.symmetricDifference([v.id]) } label: {
            HStack(spacing: 10) {
                Image(systemName: "chevron.right").font(.system(size: 9, weight: .bold)).foregroundStyle(p.text3)
                    .rotationEffect(.degrees(expanded.contains(v.id) ? 90 : 0))
                Text(v.title).font(.system(size: 13, weight: .semibold))
                Text("\(v.chapters.count) 章").font(.system(size: 11.5)).foregroundStyle(p.text3)
                Spacer()
                ProgressBar(value: v.fraction, tint: v.fraction >= 1 ? p.green : p.amber, height: 4).frame(width: 160)
                Text("\(v.ready) / \(v.total) 句").font(.system(size: 12).monospacedDigit()).foregroundStyle(p.text2)
                    .frame(width: 110, alignment: .trailing)
            }
            .padding(.horizontal, 14).frame(height: 38)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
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
            Spacer()
            Text("\(chapter.ready) / \(chapter.total)").font(.system(size: 12).monospacedDigit()).foregroundStyle(p.text2)
            Text(stateText).font(.system(size: 12, weight: .medium)).foregroundStyle(stateColor).frame(width: 60, alignment: .leading)
            Button("取消") { cancel(chapter.chapterId) }
                .buttonStyle(GhostButtonStyle(height: 24)).disabled(chapter.state != .queued)
                .opacity(chapter.state == .queued ? 1 : 0)
        }
        .padding(.leading, 36).padding(.trailing, 14).frame(height: 34)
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
