// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AppKit
import SwiftUI

/// 面包屑页头：“书架 / 书名 · 章名  N 章”，右侧导入、检查器开关、… 菜单。
struct StudioHeader: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let store: ProjectStore
    @State private var refining = false

    var body: some View {
        HStack(spacing: 6) {
            Button("书架") { model.go(.shelf) }
                .buttonStyle(.plain).foregroundStyle(p.text3).help("回到书架（⌘1）")
            Text("/").foregroundStyle(p.text3)
            Text(crumb).font(.system(size: 15, weight: .bold)).lineLimit(1)
            Text(countLabel).font(.system(size: 12)).foregroundStyle(p.text3).padding(.leading, 4).padding(.top, 2)
            Spacer(minLength: 12)
            if !model.editingMix {
                Button {
                    model.showInspector = true
                    model.inspectorTab = .casting
                } label: { Label("角色库", systemImage: "person.2") }
                    .buttonStyle(QuietButtonStyle())
                Button {
                    if let chapter = store.selectedChapterID {
                        model.mixSession = MixSession(store: store, chapter: chapter)
                    }
                } label: { Label("对白与混音", systemImage: "waveform") }
                    .buttonStyle(QuietButtonStyle())
                    .disabled(store.selectedChapterID == nil)
            }
            Button { refining = true } label: {
                Label("精修", systemImage: "slider.horizontal.3")
            }
            .buttonStyle(QuietButtonStyle()).keyboardShortcut("e", modifiers: [.command, .option])
            .help("编辑历史、场景、词典和表演（⌥⌘E）")
            .sheet(isPresented: $refining) { EditingWorkspace(store: store).environment(model) }
            Button { model.showExport() } label: {
                Label("导出", systemImage: "square.and.arrow.up")
            }.buttonStyle(QuietButtonStyle()).help("导出有声书（⌘E）")
            IconButton(systemName: "sidebar.right", help: "显示 / 隐藏检查器（⌥⌘I）", active: model.showInspector) {
                model.showInspector.toggle()
            }
            moreMenu
            QueueButton()
        }
        .font(.system(size: 15))
        .padding(.horizontal, 18)
        .frame(height: Metrics.headerHeight)
        .modifier(WindowDragArea())
    }

    private var crumb: String {
        let title = store.summary.title
        guard let chapter = store.selectedChapter else { return title }
        return "\(title) · \(chapter.title)"
    }

    private var countLabel: String {
        store.summary.volumeCount > 0 ? "\(store.summary.volumeCount) 卷 \(store.summary.chapterCount) 章"
            : "\(store.summary.chapterCount) 章"
    }

    private var moreMenu: some View {
        Menu {
            Button("导出有声书…") { model.showExport() }
            Divider()
            Button(model.settings.isDark ? "切换到浅色" : "切换到深色") { model.settings.isDark.toggle() }
            Divider()
            Button("在访达中显示") { NSWorkspace.shared.activateFileViewerSelecting([store.url]) }
        } label: {
            Image(systemName: "ellipsis").font(.system(size: 13, weight: .semibold))
                .foregroundStyle(p.text2).frame(width: 28, height: 28).contentShape(Rectangle())
        }
        .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
        .help("更多")
    }
}
