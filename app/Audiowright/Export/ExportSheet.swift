// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// E. 导出面板：左侧封面与书名，右侧选项表单；导出中 / 完成 / 失败时盖一层状态页。
/// 关闭面板（× 或 Esc）会取消正在进行的导出。
struct ExportSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    @Environment(\.closeModal) private var dismiss
    let exporter: ExportController

    private var store: ProjectStore { exporter.store }

    var body: some View {
        SheetChrome(icon: "export", title: "导出《\(store.summary.title)》",
                    subtitle: "选择拆分方式和音质，导出 M4B 有声书（每章一个文件时为 M4A）。",
                    width: 900, height: 680) {
            HStack(alignment: .top, spacing: 20) {
                coverColumn.frame(width: 210)
                ScrollView { ExportForm(exporter: exporter).padding(.trailing, 6) }
            }
            .padding(22)
            .overlay { status }
        } footer: {
            footer
        }
    }

    @ViewBuilder private var status: some View {
        switch exporter.phase {
        case .form: EmptyView()
        case .running(let progress): ExportProgressView(progress: progress) { exporter.cancel() }
        case .finished(let files): ExportDoneView(files: files)
        case .failed(let failure): ExportFailedView(exporter: exporter, failure: failure)
        }
    }

    @ViewBuilder private var footer: some View {
        Text(summary).font(.system(size: 12)).foregroundStyle(p.text2).lineLimit(1).truncationMode(.middle)
        Spacer()
        switch exporter.phase {
        case .form:
            Button("取消") { dismiss() }.buttonStyle(GhostButtonStyle(height: 32))
            Button { exporter.start() } label: {
                HStack(spacing: 6) { AWIcon("export", size: 14); Text("导出"); KeyBadge(text: "⌘↩", onAccent: true) }
            }
            .buttonStyle(PrimaryButtonStyle())
            .keyboardShortcut(.return, modifiers: .command)
            .disabled(!exporter.canStart)
            .help(exporter.startHint ?? "开始导出")
        case .running:
            Button("取消导出") { exporter.cancel() }.buttonStyle(GhostButtonStyle(height: 32))
        case .finished:
            Button("再导出一次") { exporter.backToForm() }.buttonStyle(GhostButtonStyle(height: 32))
            Button("完成") { dismiss() }.buttonStyle(PrimaryButtonStyle())
                .keyboardShortcut(.return, modifiers: .command)
        case .failed:
            Button("返回修改") { exporter.backToForm() }.buttonStyle(GhostButtonStyle(height: 32))
            Button("关闭") { dismiss() }.buttonStyle(PrimaryButtonStyle())
        }
    }

    private var summary: String {
        let count = exporter.fileCount
        let ext = exporter.split == .perChapter ? "m4a" : "m4b"
        let path = (exporter.directory.path as NSString).abbreviatingWithTildeInPath
        guard count > 0 else { return "没有要导出的章" }
        return "将生成 \(count) 个 .\(ext) 文件 · \(exporter.chapterCount) 章 · \(Format.duration(ms: exporter.estimatedMs)) · 存到 \(path)"
    }

    private var coverColumn: some View {
        VStack(alignment: .leading, spacing: 12) {
            BookCover(title: store.summary.title).frame(height: 260)
            Text(store.summary.title).font(.system(size: 16, weight: .semibold))
            Text(authorLine).font(.system(size: 12)).foregroundStyle(p.text2)
            Text("书名、作者写进文件元数据；没有封面时不嵌入封面。")
                .font(.system(size: 11)).foregroundStyle(p.text3).fixedSize(horizontal: false, vertical: true)
        }
    }

    private var authorLine: String {
        let author = store.summary.author.flatMap { $0.isEmpty ? nil : $0 } ?? "佚名"
        return "\(author) · \(store.summary.language.lowercased().hasPrefix("en") ? "English" : "中文")"
    }
}
