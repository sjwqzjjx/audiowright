// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI
import UniformTypeIdentifiers

/// 书卡片：封面、书名、作者 · 语言、进度条、“N 章 · 上次章名”。悬停浮起显示“打开”；
/// 找不到的项目（外置盘没插、被移走）变灰并写明原因。
struct BookCard: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let item: RecentProject
    let missing: Bool
    @State private var hovering = false

    var body: some View {
        Button { model.openFromShelf(item) } label: {
            VStack(alignment: .leading, spacing: 10) {
                BookCover(title: item.title, dimmed: missing)
                    .frame(height: 176)
                    .overlay(alignment: .bottomTrailing) { if hovering && !missing { openHint } }
                VStack(alignment: .leading, spacing: 3) {
                    Text(item.title).font(.system(size: 15, weight: .semibold)).lineLimit(1)
                    Text(item.authorLine).font(.system(size: 11.5)).foregroundStyle(p.text2).lineLimit(1)
                }
                Hairline()
                status
            }
            .padding(10)
            .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(p.card))
            .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous)
                .strokeBorder(hovering ? p.text3.opacity(0.6) : p.line))
            .shadow(color: .black.opacity(hovering ? (p.isDark ? 0.4 : 0.12) : 0), radius: 14, y: 6)
            .offset(y: hovering ? -2 : 0)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(model.isOpening)
        .onHover { hovering = $0 }
        .animation(.easeOut(duration: 0.15), value: hovering)
        .help(missing ? "找不到这个项目：\(item.path)" : "打开《\(item.title)》")
        .contextMenu { ShelfMenuItems(item: item, missing: missing) }
    }

    private var openHint: some View {
        HStack(spacing: 4) { Text("打开"); Image(systemName: "arrow.right") }
            .font(.system(size: 11.5, weight: .semibold)).foregroundStyle(p.onPrimary)
            .padding(.horizontal, 9).frame(height: 24)
            .background(Capsule().fill(p.primary))
            .padding(8)
            .transition(.opacity)
    }

    @ViewBuilder private var status: some View {
        let tint = missing ? p.text3 : (item.progress >= 1 ? p.green : (item.progress > 0 ? p.amber : p.text3))
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                AWIcon(missing ? "status-needs-review" : (item.progress >= 1 ? "status-done" : "status-pending"), size: 13)
                    .foregroundStyle(tint)
                Text(missing ? "找不到（外置盘未连接？）" : item.statusLabel)
                    .font(.system(size: 11.5, weight: .medium)).foregroundStyle(tint).lineLimit(1)
                Spacer()
                if !missing {
                    Text(Format.percent(item.progress)).font(.system(size: 11.5, weight: .semibold).monospacedDigit())
                        .foregroundStyle(tint)
                }
            }
            ProgressBar(value: missing ? 0 : item.progress, tint: tint, height: 4)
            Text([item.chaptersLabel, item.lastChapterTitle].compactMap { $0 }.joined(separator: " · "))
                .font(.system(size: 11)).foregroundStyle(p.text3).lineLimit(1)
        }
    }
}

/// 可导入的文件类型：EPUB / MOBI / AZW3 / PDF / TXT / Markdown。
enum ImportableTypes {
    /// 系统没有内建类型的格式按扩展名找；找不到（没有任何应用声明过）就跳过。
    static let extensions = ["md", "markdown", "mobi", "azw3", "azw", "prc"]
    static let all: [UTType] = [.epub, .pdf, .plainText]
        + extensions.compactMap { UTType(filenameExtension: $0) }
    /// 界面上列格式时统一用这一句。
    static let summary = "EPUB / MOBI / AZW3 / PDF / TXT / Markdown"
}

/// 网格最后一格：拖入文件或点按钮选文件，打开导入向导。
struct NewBookDropCard: View {
    @Environment(AppModel.self) private var model
    var minHeight: CGFloat = 296

    var body: some View {
        DropZone(icon: "import-book", title: "拖入文件到这里",
                 detail: "\(ImportableTypes.summary)\n松开后打开导入向导",
                 allowed: ImportableTypes.all) { urls in
            model.beginImport(files: urls)
        }
        .frame(minHeight: minHeight)
    }
}
