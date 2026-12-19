// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 拆分：列出本章段落，点哪段就从哪段开始拆成新的一章（新标题默认“原标题（下）”）。
struct ImportSplitPicker: View {
    @Environment(\.palette) private var p
    let store: ImportStore
    let node: PreviewNode
    let done: () -> Void
    @State private var paragraphs: [String] = []
    @State private var title = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("从哪一段开始拆出新章？").font(.system(size: 13, weight: .semibold))
            LabeledField(label: "新章标题") {
                TextField("", text: $title).textFieldStyle(.plain).fieldBox()
            }
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 2) {
                    ForEach(Array(paragraphs.enumerated()), id: \.offset) { i, text in
                        Button { split(at: i) } label: {
                            HStack(alignment: .top, spacing: 8) {
                                Text("\(i + 1)").font(.system(size: 11).monospacedDigit()).foregroundStyle(p.text3)
                                    .frame(width: 26, alignment: .trailing)
                                Text(text).font(.system(size: 12)).lineLimit(2).foregroundStyle(i == 0 ? p.text3 : p.text)
                                Spacer(minLength: 0)
                            }
                            .padding(.vertical, 5).padding(.horizontal, 6).contentShape(Rectangle())
                        }
                        .buttonStyle(.plain).disabled(i == 0)
                        .help(i == 0 ? "第一段不能拆" : "从第 \(i + 1) 段开始拆出新章")
                    }
                }
            }
            .frame(height: 280)
            if paragraphs.isEmpty { ProgressView().controlSize(.small) }
        }
        .padding(14)
        .frame(width: 420)
        .task {
            title = "\(node.title)（下）"
            paragraphs = Array(await store.paragraphs(of: node.id).prefix(Int(node.paragraphCount)))
        }
    }

    private func split(at index: Int) {
        let name = title.trimmingCharacters(in: .whitespaces)
        Task { await store.split(node.id, atParagraph: UInt32(index), title: name.isEmpty ? "\(node.title)（下）" : name) }
        done()
    }
}

/// 重命名一个卷或章。
struct ImportRenameField: View {
    let store: ImportStore
    let node: PreviewNode
    let done: () -> Void
    @State private var title = ""

    var body: some View {
        HStack(spacing: 8) {
            TextField("", text: $title).textFieldStyle(.plain).fieldBox().frame(width: 240)
                .onSubmit(save)
            Button("保存", action: save).buttonStyle(PrimaryButtonStyle())
        }
        .padding(12)
        .onAppear { title = node.title }
    }

    private func save() {
        let name = title.trimmingCharacters(in: .whitespaces)
        if !name.isEmpty && name != node.title { Task { await store.rename(node.id, name) } }
        done()
    }
}
