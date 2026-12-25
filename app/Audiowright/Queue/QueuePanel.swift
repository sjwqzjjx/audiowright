// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 渲染队列抽屉：头部（当前章、总进度、预计剩余、暂停 / 继续、全部取消、收起）、引擎条、未完成 / 已完成两个标签页、底部提示。
struct QueuePanel: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p

    private var renderer: RenderController? { model.renderer }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            header
            engineStrip
            if let list = renderer?.queueList, !list.isEmpty {
                tabs(list)
                chapterList(list)
            } else {
                placeholder(model.project == nil ? "没有打开的项目。" : "队列是空的。切换章节不会开始合成；右键章节选“渲染本章 / 整卷”，或者点“生成有声书”把全书排进队列。")
            }
            HStack {
                if let list = renderer?.queueList, list.total > 0 { Text("已显示 \(list.rows.count) / \(list.total) 章") }
                Spacer()
                Text(footer)
            }
            .font(.system(size: 11.5)).foregroundStyle(p.text3)
        }
        .awCard(radius: 16, padding: 16)
        .shadow(color: .black.opacity(p.isDark ? 0.45 : 0.12), radius: 24, y: -4)
    }

    private func tabs(_ list: QueueListStore) -> some View {
        SegmentPicker(options: QueueTab.allCases, selection: Binding(get: { list.tab }, set: { list.tab = $0 }),
                      label: \.title, count: { list.count($0) })
    }

    @ViewBuilder private func chapterList(_ list: QueueListStore) -> some View {
        if list.total == 0 {
            placeholder(list.tab == .unfinished ? "没有等待合成的章，都做完了。" : "还没有做完的章。")
        } else {
            QueueChapterList(chapters: list.rows, hasMore: list.hasMore, rendering: renderingChapters,
                             waitingText: QueueActivity.waitingText(renderer?.state),
                             loadMore: { list.loadMore() }, cancel: { renderer?.cancelChapter($0) })
                // 换标签页时从头显示
                .id(list.tab)
        }
    }

    private func placeholder(_ text: String) -> some View {
        Text(text)
            .font(.system(size: 12.5)).foregroundStyle(p.text3)
            .frame(maxWidth: .infinity, minHeight: 80)
            .background(RoundedRectangle(cornerRadius: 10).fill(p.card))
            .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(p.line))
    }

    /// 正在合成的章；其余排队的章只显示静止图标。
    private var renderingChapters: Set<Int64> {
        guard let renderer, renderer.state == .running, let store = model.project else { return [] }
        return QueueActivity.rendering(
            state: renderer.state,
            active: Set(store.chapterStatus.lazy.filter { $0.value.rendering > 0 }.map(\.key)),
            queued: renderer.queueList.unfinishedRows.map(\.chapterId),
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
                .buttonStyle(GhostButtonStyle()).disabled((renderer?.queueList.unfinishedCount ?? 0) == 0)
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
