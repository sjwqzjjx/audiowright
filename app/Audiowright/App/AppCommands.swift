// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 菜单栏命令：全局快捷键都在这里登记。M1 只登记已有的功能。
struct AppCommands: Commands {
    let model: AppModel

    var body: some Commands {
        CommandGroup(replacing: .appSettings) {
            Button("设置…") { model.openSettings() }
                .keyboardShortcut(",", modifiers: .command)
        }
        CommandGroup(replacing: .newItem) {
            Button("导入书稿…") { model.beginImport() }
                .keyboardShortcut("i", modifiers: .command)
            Divider()
            Button("导出有声书…") { model.showExport() }
                .keyboardShortcut("e", modifiers: .command)
                .disabled(model.project == nil)
        }
        CommandMenu("前往") {
            ForEach(NavItem.allCases) { item in
                Button(item.title) { go(item) }
                    .keyboardShortcut(item.shortcutKey, modifiers: .command)
            }
            Divider()
            Button(model.railExpanded ? "收起侧栏" : "展开侧栏") { model.railExpanded.toggle() }
                .keyboardShortcut("0", modifiers: .command)
        }
        CommandMenu("制作") {
            Button("生成有声书（全书排队合成）") { Task { await model.generateBook() } }
                .keyboardShortcut("g", modifiers: .command)
                .disabled(model.renderer == nil)
            Button("重新合成当前句") { regenerateSelected() }
                .keyboardShortcut("r", modifiers: .command)
                .disabled(model.project?.selectedSegmentID == nil)
            Button("当前句换一版") { regenerateSelected() }
                .keyboardShortcut("r", modifiers: [.command, .shift])
                .disabled(model.project?.selectedSegmentID == nil)
            Button("展开 / 收起当前句") { toggleDrawer() }
                .keyboardShortcut(.return, modifiers: .command)
                .disabled(model.project?.selectedSegmentID == nil)
        }
        CommandMenu("播放") {
            Button(model.player?.state == .playing ? "暂停（空格）" : "播放（空格）") { Task { await model.togglePlayback() } }
                .disabled(model.player == nil || model.project == nil)
            Button("上一句") { Task { await model.stepPlayback(-1) } }
                .keyboardShortcut(.leftArrow, modifiers: [.command, .option])
                .disabled(model.player == nil)
            Button("下一句") { Task { await model.stepPlayback(1) } }
                .keyboardShortcut(.rightArrow, modifiers: [.command, .option])
                .disabled(model.player == nil)
            Divider()
            Picker("倍速", selection: Binding(get: { model.player?.rate ?? 1 }, set: { model.player?.setRate($0) })) {
                ForEach(ChapterPlayer.rates, id: \.self) { Text(PlayerBar.label($0)).tag($0) }
            }
            .disabled(model.player == nil)
        }
        CommandGroup(after: .toolbar) {
            Button(model.settings.isDark ? "切换到浅色" : "切换到深色") { model.settings.isDark.toggle() }
                .keyboardShortcut("l", modifiers: [.command, .shift])
            Button(model.showInspector ? "隐藏检查器" : "显示检查器") { model.showInspector.toggle() }
                .keyboardShortcut("i", modifiers: [.command, .option])
        }
    }

    private func go(_ item: NavItem) {
        switch item {
        case .mix: model.openMixStudio()
        case .voices: model.showVoiceStudio = true
        case .queue: model.showQueue.toggle()
        case .shelf: model.go(.shelf)
        case .studio: model.go(.studio)
        }
    }

    private func regenerateSelected() {
        guard let id = model.project?.selectedSegmentID else { return }
        Task { await model.renderer?.regenerate(id) }
    }

    private func toggleDrawer() {
        guard let store = model.project, let id = store.selectedSegmentID else { return }
        store.expandedSegmentID = store.expandedSegmentID == id ? nil : id
    }
}
