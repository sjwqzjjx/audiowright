// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AppKit
import UniformTypeIdentifiers
import AWCore
import SwiftUI

/// 导出面板：响度预设（标准 / ACX / 播客）及说明。
struct LoudnessField: View {
    @Environment(\.palette) private var p
    @Bindable var exporter: ExportController

    var body: some View {
        LabeledField(label: "响度") {
            VStack(alignment: .leading, spacing: 6) {
                SegmentPicker(options: ExportController.loudnessPresets, selection: $exporter.settings.loudness,
                              label: \.title)
                Text(exporter.settings.loudness.note)
                    .font(.system(size: 11.5)).foregroundStyle(p.text3).fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}

/// 导出面板：写进文件的元数据（书名、作者、朗读者、年份、类型、简介）。默认取导入时的元数据，按书保存。
struct MetadataFields: View {
    @Environment(\.palette) private var p
    @Bindable var exporter: ExportController

    var body: some View {
        LabeledField(label: "元数据（写进文件，按书保存）") {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 10) {
                    field("书名", text: $exporter.settings.metadata.title)
                    field("作者", text: $exporter.settings.metadata.author)
                }
                HStack(spacing: 10) {
                    field("朗读者", text: $exporter.settings.metadata.narrator)
                    field("年份", text: $exporter.settings.metadata.year, help: "年份：如 2026、2026-05 或 2026-05-01")
                        .frame(width: 90)
                    field("类型", text: $exporter.settings.metadata.genre).frame(width: 130)
                }
                TextField("简介（可不填）", text: $exporter.settings.metadata.description, axis: .vertical)
                    .textFieldStyle(.plain).font(.system(size: 12.5)).lineLimit(2...5)
                    .fieldBox()
            }
        }
    }

    private func field(_ placeholder: String, text: Binding<String>, help: String? = nil) -> some View {
        TextField(placeholder, text: text)
            .textFieldStyle(.plain).font(.system(size: 12.5))
            .fieldBox()
            .help(help ?? placeholder)
    }
}

/// 导出面板左栏：封面预览与来源选择、书名作者。
struct ExportCoverColumn: View {
    @Environment(\.palette) private var p
    @Bindable var exporter: ExportController

    private var title: String { exporter.settings.metadata.title }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            cover.frame(height: 260)
            HStack(spacing: 8) {
                MenuField(title: exporter.settings.cover.title, options: exporter.coverChoices.map(\.title), height: 28) { name in
                    if let choice = exporter.coverChoices.first(where: { $0.title == name }) { exporter.settings.cover = choice }
                }
                Button("选择图片…", action: choose).buttonStyle(GhostButtonStyle(height: 28))
                    .help("选一张 JPEG 或 PNG 作为封面")
            }
            Text(title.isEmpty ? "（未填书名）" : title).font(.system(size: 16, weight: .semibold))
            Text(authorLine).font(.system(size: 12)).foregroundStyle(p.text2)
            Text("封面和元数据写进文件；M4B 旁边另出同名 .cue.txt 章节表。")
                .font(.system(size: 11)).foregroundStyle(p.text3).fixedSize(horizontal: false, vertical: true)
        }
    }

    @ViewBuilder private var cover: some View {
        if let path = exporter.coverPreviewPath, let image = NSImage(contentsOfFile: path) {
            Image(nsImage: image).resizable().aspectRatio(contentMode: .fit)
                .clipShape(RoundedRectangle(cornerRadius: 6))
                .frame(maxWidth: .infinity)
        } else {
            BookCover(title: title)
        }
    }

    private var authorLine: String {
        let m = exporter.settings.metadata
        let author = m.author.isEmpty ? "佚名" : m.author
        return m.narrator.isEmpty ? author : "\(author) · 朗读 \(m.narrator)"
    }

    private func choose() {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowedContentTypes = [.jpeg, .png]
        panel.prompt = "用作封面"
        if panel.runModal() == .OK, let url = panel.url { exporter.chooseCover(url: url) }
    }
}
