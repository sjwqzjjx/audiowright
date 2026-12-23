// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 侧栏与「前往」菜单共用入口和快捷键。
enum NavItem: String, CaseIterable, Identifiable {
    case shelf, voices, assets

    var destination: AppModel.Nav {
        switch self {
        case .shelf: .shelf
        case .voices: .voices
        case .assets: .assets
        }
    }
    var id: String { rawValue }

    var icon: String {
        switch self {
        case .voices: "voice-library"
        case .shelf: "library"
        case .assets: "asset-library"
        }
    }

    var title: String {
        switch self {
        case .voices: "声音库"
        case .shelf: "书架"
        case .assets: "素材库"
        }
    }

    var shortcutKey: KeyEquivalent {
        switch self {
        case .voices: "2"
        case .shelf: "1"
        case .assets: "3"
        }
    }

    var shortcutLabel: String { "⌘" + String(shortcutKey.character) }
}

/// 左侧整列侧栏：收起按钮 → 搜索 → 主导航 → 底部本机引擎、设置、深浅切换。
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
                            selected: model.nav == item.destination || (item == .shelf && model.nav == .studio),
                            expanded: expanded) {
                    model.go(item.destination)
                }
            }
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
