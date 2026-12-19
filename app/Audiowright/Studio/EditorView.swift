// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 中间编辑器：工具条（本章搜索 + 统计），一张大圆角卡片装句子列表，卡片底部是播放条（占位），
/// 卡片下方是渲染状态、暂停 / 继续、生成有声书、导出（占位）。
struct EditorView: View {
    @Environment(\.palette) private var p
    let store: ProjectStore
    @State private var search = ""

    private var visible: [SegmentInfo] {
        let q = search.trimmingCharacters(in: .whitespaces)
        guard !q.isEmpty else { return store.segments }
        return store.segments.filter { $0.textRaw.localizedCaseInsensitiveContains(q) }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            toolbar
            VStack(spacing: 0) {
                columnHeader.padding(.horizontal, 6)
                Hairline()
                list
                Hairline()
                PlaybackPlaceholder()
            }
            .background(RoundedRectangle(cornerRadius: Metrics.cardRadius, style: .continuous).fill(p.card))
            .clipShape(RoundedRectangle(cornerRadius: Metrics.cardRadius, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: Metrics.cardRadius, style: .continuous).strokeBorder(p.line))
            RenderActions(store: store)
        }
        .padding(.horizontal, 12)
        .frame(maxWidth: .infinity)
    }

    private var toolbar: some View {
        HStack(spacing: 4) {
            Spacer(minLength: 12)
            HeaderSearchField(prompt: "搜索本章（已读入的句子）", text: $search, width: 220, shortcut: "f")
            Text(stats).font(.system(size: 11.5).monospacedDigit()).foregroundStyle(p.text3)
                .lineLimit(1).fixedSize().padding(.leading, 8)
        }
        .frame(height: 34)
    }

    private var stats: String {
        guard let c = store.selectedChapter else { return "" }
        return "\(c.segmentCount) 句 · \(Format.wan(UInt64(c.charCount))) · 预计时长\(Format.duration(ms: c.estDurationMs))"
    }

    private var list: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(spacing: 2) {
                    ForEach(visible, id: \.id) { s in
                        SentenceRow(store: store, segment: s).id(s.id)
                            .onAppear { if s.id == store.segments.last?.id { Task { await store.loadNextPage() } } }
                        if store.expandedSegmentID == s.id {
                            SentenceDrawer(store: store, segment: s).padding(.vertical, 4).padding(.horizontal, 6)
                        }
                    }
                    if store.isLoadingPage { ProgressView().controlSize(.small).padding(10) }
                    if visible.isEmpty && !search.isEmpty {
                        Text("本章已读入的句子里没有“\(search)”").font(.system(size: 12.5)).foregroundStyle(p.text3).padding(24)
                    }
                }
                .padding(.horizontal, 8).padding(.vertical, 6)
            }
            .onChange(of: store.selectedChapterID) { _, _ in
                search = ""
                if let first = store.segments.first { proxy.scrollTo(first.id, anchor: .top) }
            }
        }
    }

    private var columnHeader: some View {
        HStack(spacing: 0) {
            Text("行号").frame(width: 56, alignment: .trailing)
            Text("类型").frame(width: 84, alignment: .leading).padding(.leading, 18)
            Text("句子")
            Spacer()
            Text("状态").frame(width: 96, alignment: .trailing)
        }
        .font(.system(size: 11, weight: .medium)).foregroundStyle(p.text3)
        .padding(.horizontal, 12).frame(height: 30)
    }
}

/// 卡片下方：左侧渲染状态和队列入口，右侧“暂停 / 继续渲染”、“生成有声书”、“导出…”（占位）。
private struct RenderActions: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let store: ProjectStore

    private var renderer: RenderController? { model.renderer }
    private var paused: Bool { renderer?.state == .paused }

    var body: some View {
        HStack(spacing: 10) {
            Group {
                if renderer?.state == .running { SpinningIcon(size: 14) } else { AWIcon("status-pending", size: 14) }
            }
            .foregroundStyle(p.amber)
            Text(RenderText.line(renderer, store: store))
                .font(.system(size: 12.5, weight: .medium).monospacedDigit()).foregroundStyle(p.text2).lineLimit(1)
            Button { model.showQueue.toggle() } label: {
                HStack(spacing: 5) {
                    AWIcon("render-queue", size: 13)
                    Text("队列")
                    if let failed = renderer?.failed, failed > 0 {
                        Text("\(failed)").font(.system(size: 10, weight: .bold)).foregroundStyle(.white)
                            .frame(minWidth: 15, minHeight: 15).background(Circle().fill(p.red))
                    }
                }
            }
            .buttonStyle(QuietButtonStyle()).help("打开渲染队列（⌘4）")
            Spacer()
            if let renderer, renderer.needsRetry {
                Button("重试连接") { Task { await renderer.retryConnection() } }
                    .buttonStyle(GhostButtonStyle(height: 32)).help("推理服务或模型就绪后重新连接本机引擎")
            } else {
                Button(paused ? "继续渲染" : "暂停渲染") { paused ? renderer?.resume() : renderer?.pause() }
                    .buttonStyle(GhostButtonStyle(height: 32)).disabled(renderer == nil)
            }
            Button("生成有声书") { Task { await renderer?.enqueueBook() } }
                .buttonStyle(PrimaryButtonStyle(height: 32)).disabled(renderer == nil)
                .help("把全书排进队列合成（⌘G）")
            Button("导出…") {}.buttonStyle(GhostButtonStyle(height: 32)).disabled(true).opacity(0.45)
                .help("导出 M4B 下一步接入")
        }
        .padding(.bottom, 2)
    }
}

/// 播放条占位：外观照正式版，全部禁用，提示下一步接入。
struct PlaybackPlaceholder: View {
    @Environment(\.palette) private var p

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: "backward.end.fill").font(.system(size: 11))
            Image(systemName: "play.fill").font(.system(size: 13))
                .frame(width: 30, height: 30).background(Circle().fill(p.hover))
            Image(systemName: "forward.end.fill").font(.system(size: 11))
            Text("0:00").font(.system(size: 12).monospacedDigit())
            Capsule().fill(p.line).frame(height: 3)
            Text("播放下一步接入").font(.system(size: 11.5)).foregroundStyle(p.text3)
            Text("1.0×").font(.system(size: 11.5).monospacedDigit())
        }
        .foregroundStyle(p.text3)
        .padding(.horizontal, 14).frame(height: 50)
        .help("播放下一步接入")
    }
}
