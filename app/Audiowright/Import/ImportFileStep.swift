// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 第 ① 步：拖入或选择一个文件；读取中转圈，失败写明原因。
struct ImportFileStep: View {
    @Environment(\.palette) private var p
    let store: ImportStore

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            DropZone(icon: "import-book", title: "把书稿拖到这里",
                     detail: "EPUB、MOBI、AZW3、PDF、TXT、Markdown 都可以；一次导入一本",
                     allowed: ImportableTypes.all) { urls in
                if let url = urls.first { Task { await store.open(url) } }
            }
            .disabled(store.phase == .opening)
            if let url = store.fileURL { fileRow(url) }
        }
    }

    private func fileRow(_ url: URL) -> some View {
        HStack(spacing: 10) {
            AWIcon("book-cover", size: 16).foregroundStyle(p.glyph)
            Text(url.lastPathComponent).font(.system(size: 13, weight: .medium)).lineLimit(1).truncationMode(.middle)
            Spacer()
            status
        }
        .padding(.horizontal, 14).frame(minHeight: 40)
        .awCard(padding: 0)
    }

    @ViewBuilder private var status: some View {
        switch store.phase {
        case .opening:
            HStack(spacing: 6) {
                ProgressView().controlSize(.small)
                Text("正在读取…").font(.system(size: 11.5)).foregroundStyle(p.text2)
            }
        case .failed(let message):
            Text(message).font(.system(size: 11.5)).foregroundStyle(p.red).lineLimit(2)
        default:
            if let preview = store.preview {
                Text("已就绪 · \(preview.chapterCount) 章 · \(Format.wan(preview.totalChars))")
                    .font(.system(size: 11.5)).foregroundStyle(p.green)
            }
        }
    }
}
