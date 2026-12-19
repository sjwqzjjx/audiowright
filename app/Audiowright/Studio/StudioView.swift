// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 制作页：面包屑页头 + 章节栏 + 编辑器卡片 + 可折叠检查器，窗口底部一行灰色状态。
struct StudioView: View {
    @Environment(AppModel.self) private var model
    let store: ProjectStore

    var body: some View {
        VStack(spacing: 0) {
            StudioHeader(store: store)
            if let message = model.studioMessage {
                NoticeBanner(text: message) { model.dismissStudioMessage() }
                    .padding(.horizontal, 18).padding(.bottom, 8)
                    .transition(.opacity)
            }
            if store.chapters.isEmpty {
                EmptyProjectView(message: "这个项目里还没有章节。")
            } else {
                HStack(spacing: 0) {
                    ChapterSidebar(store: store).frame(width: Metrics.sidebarWidth)
                    EditorView(store: store)
                    if model.showInspector {
                        InspectorView(store: store)
                            .frame(width: Metrics.inspectorWidth)
                            .padding(.trailing, 12)
                            .transition(.move(edge: .trailing).combined(with: .opacity))
                    }
                }
                StudioStatusLine(store: store)
            }
        }
    }
}

/// 窗口底部一行灰色状态：渲染进度、模型档位、操作提示。
private struct StudioStatusLine: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let store: ProjectStore

    var body: some View {
        HStack(spacing: 6) {
            Circle().fill(dotColor).frame(width: 6, height: 6)
            Text(RenderText.line(model.renderer, store: store))
            Text("·")
            Text(model.renderer?.profile.summary ?? model.settings.renderProfile.summary)
            Spacer()
            Text("单击选择 · 双击编辑 · ⌘↩ 展开 · ⌘R 重合成")
        }
        .font(.system(size: 11.5).monospacedDigit())
        .foregroundStyle(p.text3)
        .lineLimit(1)
        .padding(.horizontal, 18)
        .frame(height: 30)
    }

    private var dotColor: Color {
        switch model.renderer?.state {
        case .running: p.amber
        case .engineUnavailable: p.red
        case .idle: p.green
        default: p.text3
        }
    }
}

/// 渲染状态的中文说明（状态行、卡片下方共用）。
enum RenderText {
    @MainActor
    static func line(_ renderer: RenderController?, store: ProjectStore) -> String {
        guard let renderer else { return "渲染器没有运行" }
        let chapter = store.selectedChapter?.displayTitle ?? ""
        let failed = renderer.failed > 0 ? "，\(renderer.failed) 句失败可重试" : ""
        switch renderer.state {
        case .stopped: return "渲染器已停止"
        case .paused: return "已暂停：已合成的句子会保留，“继续渲染”接着做"
        case .idle: return "队列已空\(failed)"
        case .engineUnavailable(let message): return CoreErrorText.engineUnavailable(message)
        case .running:
            let eta = store.chapterStatus[store.selectedChapterID ?? -1].map { "，\(Format.duration(ms: $0.estRemainingMs))" } ?? ""
            return "合成中：\(chapter) \(Format.percent(chapterFraction(store)))\(eta)\(failed)"
        }
    }

    @MainActor
    static func chapterFraction(_ store: ProjectStore) -> Double {
        guard let id = store.selectedChapterID, let s = store.chapterStatus[id], s.total > 0 else { return 0 }
        return Double(s.ready) / Double(s.total)
    }
}
