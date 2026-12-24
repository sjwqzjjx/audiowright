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
            if let renderer = model.renderer, case .storageUnavailable(let message) = renderer.state {
                StorageBanner(text: message) { Task { await model.retryRendering() } }
                    .padding(.horizontal, 18).padding(.bottom, 8)
                    .transition(.opacity)
            }
            RenderAlertBanners()
                .padding(.horizontal, 18)
            if let message = model.studioMessage {
                NoticeBanner(text: message) { model.dismissStudioMessage() }
                    .padding(.horizontal, 18).padding(.bottom, 8)
                    .transition(.opacity)
            }
            if let session = model.mixSession, session.store === store {
                MixStudio(model: model, session: session)
                    .id(ObjectIdentifier(session))
            } else if store.chapters.isEmpty {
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
        .task(id: model.casting?.previewKey) { await model.casting?.refreshPreview() }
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
            Text(RenderText.line(model.renderer, store: store, awaitingCasting: model.awaitingCastingApply))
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
        case .engineUnavailable, .storageUnavailable: p.red
        // 云端暂停时本机做完了也还有云端句子没做：不显示“完成”的绿色
        case .idle where model.renderer?.cloudPausedMessage != nil: p.amber
        case .idle: p.green
        default: p.text3
        }
    }
}

/// 渲染状态的中文说明（状态行、卡片下方共用）。
enum RenderText {
    @MainActor
    static func line(_ renderer: RenderController?, store: ProjectStore, awaitingCasting: Bool = false) -> String {
        guard let renderer else { return "渲染器没有运行" }
        if awaitingCasting, [.paused, .idle].contains(renderer.state) || renderer.isHeldForCasting {
            return "多人演播：选角审核应用后开始整书合成"
        }
        if renderer.pausedAfterImport, renderer.state == .paused {
            return "还没开始合成：可在“选角”页开始选角，或点“继续渲染”先用书的声音合成"
        }
        if renderer.isHeldForCasting { return "选角中，合成已暂停：选角结束后自动继续" }
        if renderer.state == .paused, renderer.cloudBlock != nil || renderer.spendLimitMessage != nil {
            return "已暂停：先处理上方的提示"
        }
        let chapter = store.selectedChapter?.displayTitle ?? ""
        let failed = renderer.failed > 0 ? "，\(renderer.failed) 句失败可重试" : ""
        if let text = state(renderer.state) { return text }
        // 云端暂停时本机照常合成：进度照常显示，末尾标一句
        let cloud = renderer.cloudPausedMessage == nil ? "" : " · 云端已暂停"
        switch renderer.state {
        case .idle where renderer.cloudPausedMessage != nil:
            return "本机句子已合成完，云端句子未完成（云端已暂停）\(failed)：处理好后点“继续”"
        case .idle where chapterFraction(store) < 1:
            return "队列已空\(failed)\(cloud)：右键章节可渲染本章，或点“生成有声书”"
        case .idle: return "队列已空\(failed)\(cloud)"
        default:
            let eta = store.chapterStatus[store.selectedChapterID ?? -1].map { "，\(Format.duration(ms: $0.estRemainingMs))" } ?? ""
            return "合成中：\(chapter) \(Format.percent(chapterFraction(store)))\(eta)\(failed)\(cloud)"
        }
    }

    /// 不依赖进度的状态说明（合成中、队列已空返回 nil）。
    static func state(_ state: RenderController.State) -> String? {
        switch state {
        case .stopped: "渲染器已停止"
        case .paused: "已暂停：已合成的句子会保留，“继续渲染”接着做"
        case .engineUnavailable(let message): CoreErrorText.engineUnavailable(message)
        case .storageUnavailable(let message): message
        case .running, .idle: nil
        }
    }

    @MainActor
    static func chapterFraction(_ store: ProjectStore) -> Double {
        guard let id = store.selectedChapterID, let s = store.chapterStatus[id], s.total > 0 else { return 0 }
        return Double(s.ready) / Double(s.total)
    }
}

/// 存放位置不可用（磁盘满、外置盘断开）：红色横幅，不能关，只能处理后点“重试”。
struct StorageBanner: View {
    @Environment(\.palette) private var p
    let text: String
    let onRetry: () -> Void

    var body: some View {
        HStack(spacing: 10) {
            AWIcon("status-failed", size: 15).foregroundStyle(p.red)
            Text(text).font(.system(size: 12.5)).lineLimit(2).textSelection(.enabled)
            Spacer(minLength: 8)
            Button("重试", action: onRetry).buttonStyle(GhostButtonStyle(height: 28))
                .help("腾出空间或接好外置盘后，从暂停处继续合成")
        }
        .padding(.horizontal, 14).padding(.vertical, 8)
        .background(RoundedRectangle(cornerRadius: 10).fill(p.elevated))
        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(p.red.opacity(0.5)))
    }
}
