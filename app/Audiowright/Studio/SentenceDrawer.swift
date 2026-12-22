// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 句子抽屉：声音与情绪（多人模式）、朗读文本覆盖（不改原文，只改念出来的字，例如多音字、数字读法）与“换一版”。
struct SentenceDrawer: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let store: ProjectStore
    let segment: SegmentInfo
    @State private var spoken = ""
    @State private var saving = false

    private var changed: Bool { spoken.trimmingCharacters(in: .whitespacesAndNewlines) != segment.textSpoken }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if segment.kind == .dialogue || segment.kind == .narration {
                DrawerVoiceEmotion(store: store, segment: segment)
                Hairline()
            }
            HStack(spacing: 5) {
                AWIcon("edit-sentence", size: 13).foregroundStyle(p.text3)
                Text("朗读文本").font(.system(size: 12, weight: .semibold)).foregroundStyle(p.text2)
                Text(segment.spokenOverride ? "已手动改过" : "默认与原文一致（数字、符号已转成读法）")
                    .font(.system(size: 11.5)).foregroundStyle(p.text3)
                Spacer()
            }
            TextField("", text: $spoken, axis: .vertical)
                .textFieldStyle(.plain).font(.system(size: 13.5)).lineLimit(1...4)
                .fieldBox()
            HStack(spacing: 8) {
                Button("保存朗读文本", action: save).buttonStyle(PrimaryButtonStyle(height: 28))
                    .disabled(!changed || saving || spoken.trimmingCharacters(in: .whitespaces).isEmpty)
                if segment.spokenOverride {
                    Button("恢复原文", action: restore).buttonStyle(GhostButtonStyle(height: 28))
                        .help("去掉手动改的朗读文本，按原文重新生成读法")
                }
                Spacer()
                Button(action: regenerate) {
                    HStack(spacing: 5) { AWIcon("rerender", size: 13); Text("换一版"); KeyBadge(text: "⇧⌘R") }
                }
                .buttonStyle(GhostButtonStyle(height: 28)).disabled(model.renderer == nil)
                .help("用同样的文字重新合成这一句（⇧⌘R）")
            }
        }
        .padding(14)
        .background(RoundedRectangle(cornerRadius: 12).fill(p.card))
        .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(p.accent.opacity(0.35)))
        .onAppear { spoken = segment.textSpoken }
        .onChange(of: segment.textSpoken) { _, new in spoken = new }
    }

    private func save() {
        let text = spoken.trimmingCharacters(in: .whitespacesAndNewlines)
        saving = true
        Task {
            if await store.setSpokenText(segment.id, text) { model.afterEdit() }
            saving = false
        }
    }

    /// 只去掉朗读覆盖，保留句子身份和选角草稿。
    private func restore() {
        Task {
            let id = segment.id
            if let fresh = await store.write({ project in
                try project.resetSpoken(id: id)
                return try project.segment(id: id)
            }) {
                store.replace(fresh)
                store.expandedSegmentID = nil
                model.afterEdit()
            }
        }
    }

    private func regenerate() {
        Task { await model.renderer?.regenerate(segment.id) }
    }
}
