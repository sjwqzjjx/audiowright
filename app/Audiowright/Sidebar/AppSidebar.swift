// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 侧栏与「前往」菜单共用入口和快捷键。
enum NavItem: String, CaseIterable, Identifiable {
    case shelf, voices, studio, queue, mix
    var id: String { rawValue }

    var icon: String {
        switch self {
        case .voices: "voice-library"
        case .shelf: "library"
        case .studio: "text-view"
        case .queue: "render-queue"
        case .mix: "music"
        }
    }

    var title: String {
        switch self {
        case .voices: "声音库"
        case .shelf: "书架"
        case .studio: "制作"
        case .queue: "渲染队列"
        case .mix: "对白与混音"
        }
    }

    var shortcutKey: KeyEquivalent {
        switch self {
        case .voices: "2"
        case .shelf: "1"
        case .studio: "3"
        case .queue: "4"
        case .mix: "5"
        }
    }

    var shortcutLabel: String { "⌘" + String(shortcutKey.character) }
}

/// 左侧整列侧栏：收起按钮 → 搜索 → 主导航 → “工具”（导入书籍 / 导出）→ 底部本机引擎、设置、深浅切换。
struct AppSidebar: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p

    private var expanded: Bool { model.railExpanded }

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            topRow
            if expanded { SidebarSearch().padding(.bottom, 10) }
            ForEach(NavItem.allCases) { item in
                SidebarItem(icon: item.icon, title: item.title, shortcut: item.shortcutLabel,
                            badge: badge(for: item), selected: isSelected(item), expanded: expanded) {
                    select(item)
                }
            }
            sectionLabel("工具")
            SidebarItem(icon: "import-book", title: "导入书籍", shortcut: "⌘I", selected: model.sheet == .importBook,
                        expanded: expanded) { model.beginImport() }
            SidebarItem(icon: "export", title: "导出", shortcut: "⌘E", selected: model.sheet == .export,
                        expanded: expanded) { model.showExport() }
                .disabled(!model.hasProject)
                .help(model.hasProject ? "导出 M4B 有声书" : "先打开一本书")
            Spacer(minLength: 12)
            engineRow
            settingsRow
        }
        .padding(.horizontal, 10)
        .padding(.bottom, 12)
        .frame(width: expanded ? Metrics.railExpandedWidth : Metrics.railWidth)
        .frame(maxHeight: .infinity, alignment: .top)
        .background(p.sidebar)
    }

    @ViewBuilder private var topRow: some View {
        let toggle = IconButton(systemName: "sidebar.left", help: expanded ? "收起侧栏（⌘0）" : "展开侧栏（⌘0）") {
            model.railExpanded.toggle()
        }
        if expanded {
            HStack { Spacer(); toggle }
                .frame(height: Metrics.headerHeight)
                .modifier(WindowDragArea())
        } else {
            Color.clear.frame(height: Metrics.headerHeight).modifier(WindowDragArea())
            toggle.frame(maxWidth: .infinity).padding(.bottom, 8)
        }
    }

    @ViewBuilder private func sectionLabel(_ text: String) -> some View {
        if expanded {
            Text(text)
                .font(.system(size: 11.5, weight: .medium))
                .foregroundStyle(p.text3)
                .padding(.leading, 10).padding(.top, 18).padding(.bottom, 4)
        } else {
            Hairline().padding(.horizontal, 10).padding(.vertical, 12)
        }
    }

    private var engineRow: some View {
        SidebarItem(systemIcon: "cpu", title: "本机引擎", shortcut: model.engine.shortLabel, dot: engineDot,
                    expanded: expanded) {
            model.openSettings(.models)
        }
        .help(model.engine.summary + "，点开模型设置")
    }

    private var engineDot: Color {
        switch model.engine.state {
        case .ready: p.green
        case .checking: p.amber
        case .unavailable: p.red
        }
    }

    private var settingsRow: some View {
        HStack(spacing: 4) {
            SidebarItem(icon: "settings", title: "设置", shortcut: "⌘,", selected: model.showSettings,
                        expanded: expanded) {
                model.openSettings()
            }
            if expanded {
                IconButton(systemName: model.settings.isDark ? "sun.max" : "moon",
                           help: "\(model.settings.theme.name)：切换到\(model.settings.isDark ? "浅色" : "深色")（⇧⌘L）") {
                    withAnimation(.easeInOut(duration: 0.25)) { model.settings.isDark.toggle() }
                }
            }
        }
    }

    private func badge(for item: NavItem) -> RailBadge? {
        guard item == .queue, let r = model.renderer else { return nil }
        if r.failed > 0 { return .alert(Int(r.failed)) }
        guard r.queued > 0, r.ready < r.queued else { return nil }
        return .progress(Int(r.fraction * 100))
    }

    private func isSelected(_ item: NavItem) -> Bool {
        switch item {
        case .voices: model.showVoiceStudio
        case .mix: model.showMixStudio
        case .queue: model.showQueue
        case .shelf: model.nav == .shelf && !model.showQueue
        case .studio: model.nav == .studio && !model.showQueue
        }
    }

    private func select(_ item: NavItem) {
        switch item {
        case .voices: model.showVoiceStudio = true
        case .mix: model.openMixStudio()
        case .queue: model.showQueue.toggle()
        case .shelf: model.go(.shelf)
        case .studio: model.go(.studio)
        }
    }
}

/// 侧栏搜索框：⌘K 聚焦，回车把关键词带到书架搜索。
private struct SidebarSearch: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    @State private var text = ""
    @FocusState private var focused: Bool

    var body: some View {
        HStack(spacing: 7) {
            Image(systemName: "magnifyingglass").font(.system(size: 11.5)).foregroundStyle(p.text3)
            TextField("搜索书籍", text: $text)
                .textFieldStyle(.plain).font(.system(size: 12.5)).focused($focused)
                .onSubmit {
                    model.shelfQuery = text
                    model.go(.shelf)
                    text = ""
                }
            KeyBadge(text: "⌘K")
        }
        .padding(.horizontal, 9).frame(height: 30)
        .background(RoundedRectangle(cornerRadius: 8).fill(p.field))
        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(focused ? p.text3 : p.line))
        .background(Button("") { focused = true }.keyboardShortcut("k", modifiers: .command).hidden())
    }
}
