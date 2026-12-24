// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 导入向导：① 选文件 → ② 确认分章 → ③ 语言、旁白声音、单人 / 多人、保存位置 → 建项目进度。
struct ImportWizard: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let store: ImportStore

    static let steps = ["选择文件", "确认分章", "声音与朗读方式"]

    var body: some View {
        SheetChrome(icon: "import-book", title: "导入书籍",
                    subtitle: "支持 \(ImportableTypes.summary)。先确认分章，再选旁白声音和朗读方式。",
                    steps: Self.steps, step: min(store.step, 2)) {
            Group {
                switch store.step {
                case 0: ImportFileStep(store: store)
                case 1: ImportTreeStep(store: store)
                case 2: ImportVoiceStep(store: store)
                default: ImportProgressStep(store: store)
                }
            }
            .padding(24)
            .transition(.opacity)
        } footer: {
            footerInfo
            Spacer()
            if store.step == 3 {
                Button("取消") { store.cancel() }.buttonStyle(GhostButtonStyle(height: 32))
                    .help("停止建项目，已写的文件会删掉")
            } else {
                buttons
            }
        }
        .environment(\.closeModal, ModalCloser { model.closeImport() })
        .onDisappear { model.voicePreview.stop() }
    }

    @ViewBuilder private var buttons: some View {
        Button("取消") { model.closeImport() }.buttonStyle(GhostButtonStyle(height: 32))
        if store.step > 0 {
            Button { withAnimation { store.step -= 1 } } label: {
                HStack(spacing: 6) { Image(systemName: "chevron.left"); Text("上一步") }
            }
            .buttonStyle(GhostButtonStyle(height: 32))
        }
        Button { advance() } label: {
            HStack(spacing: 6) {
                Text(store.step == 2 ? "开始制作" : "下一步")
                Image(systemName: store.step == 2 ? "play.fill" : "chevron.right")
                KeyBadge(text: "⌘↩", onAccent: true)
            }
        }
        .buttonStyle(PrimaryButtonStyle())
        .keyboardShortcut(.return, modifiers: .command)
        .disabled(!canAdvance)
        .opacity(canAdvance ? 1 : 0.5)
    }

    private var canAdvance: Bool {
        switch store.step {
        case 0: store.preview != nil && store.phase != .opening
        case 1: store.narratedChapterCount > 0
        default: store.phase != .creating
        }
    }

    private var footerInfo: some View {
        Group {
            switch store.step {
            case 0: Text(store.preview == nil ? "先拖入或选择一个文件" : "已读取《\(store.preview?.title ?? "")》")
            case 1:
                Text("朗读 \(store.narratedChapterCount) / \(store.chapters.count) 章 · \(Format.wan(store.narratedChars)) · 有声书\(Format.duration(ms: store.narratedDurationMs))")
            case 2:
                Text("旁白：\(VoiceCatalog.option(store.voiceID).name) · 有声书\(Format.duration(ms: store.narratedDurationMs)) · 本机 \(model.settings.renderProfile.summary)合成")
            default: Text("正在建项目，章节越多越久")
            }
        }
        .font(.system(size: 12).monospacedDigit()).foregroundStyle(p.text2)
    }

    private func advance() {
        switch store.step {
        case 0: withAnimation { store.step += 1 }
        case 1:
            Task {
                await store.prepareNarrationChoice()
                withAnimation { store.step += 1 }
            }
        default:
            model.voicePreview.stop()
            Task {
                let mode = store.narrationMode
                if let summary = await store.create() { await model.finishImport(summary, narration: mode) }
            }
        }
    }
}
