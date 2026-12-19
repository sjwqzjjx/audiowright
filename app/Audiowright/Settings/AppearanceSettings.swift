// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 设置 · 外观：深浅模式、7 套配色（每套带深 / 浅两个小预览）、角色色板。
struct AppearanceSettings: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p

    var body: some View {
        @Bindable var settings = model.settings
        SettingsSection(title: "深浅模式",
                        note: "每套配色都有深色和浅色两个版本。侧栏底部的太阳 / 月亮按钮（⇧⌘L）在当前配色里切换深浅。") {
            SegmentPicker(options: [true, false], selection: $settings.isDark, label: { $0 ? "深色" : "浅色" })
        }
        SettingsSection(title: "配色") {
            LazyVGrid(columns: [GridItem(.flexible(), spacing: 12), GridItem(.flexible(), spacing: 12)], spacing: 12) {
                ForEach(ThemePreset.all) { theme in
                    ThemeTile(theme: theme, selected: settings.themeID == theme.id) { settings.themeID = theme.id }
                }
            }
        }
        SettingsSection(title: "角色色板", note: "12 色；M1 用前三色区分旁白、对白、标题，之后按角色出场顺序分配。") {
            HStack(spacing: 6) {
                ForEach(0..<12, id: \.self) { i in
                    VStack(spacing: 4) {
                        Circle().fill(p.role(i)).frame(width: 22, height: 22)
                        Text(RolePalette.names[i]).font(.system(size: 10)).foregroundStyle(p.text3)
                    }
                    .frame(maxWidth: .infinity)
                }
            }
        }
    }
}

/// 一套配色的选择卡：深浅两个迷你窗口预览 + 名字 + 风格说明。
private struct ThemeTile: View {
    @Environment(\.palette) private var p
    let theme: ThemePreset
    let selected: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 6) {
                    MiniWindow(palette: theme.palette(dark: true))
                    MiniWindow(palette: theme.palette(dark: false))
                }
                .frame(height: 64)
                HStack(spacing: 6) {
                    Text(theme.name).font(.system(size: 13.5, weight: .semibold))
                    Text(theme.englishName).font(.system(size: 11.5)).foregroundStyle(p.text3)
                    Spacer()
                    if selected { AWIcon("status-done", size: 15).foregroundStyle(p.glyph) }
                }
                Text(theme.mood).font(.system(size: 11.5)).foregroundStyle(p.text2).lineLimit(1)
                Text("适合：\(theme.suited)").font(.system(size: 11)).foregroundStyle(p.text3).lineLimit(1)
            }
            .padding(10)
            .background(RoundedRectangle(cornerRadius: 12).fill(selected ? p.selFill : p.hover.opacity(0.5)))
            .overlay(RoundedRectangle(cornerRadius: 12)
                .strokeBorder(selected ? p.selText.opacity(0.5) : p.line, lineWidth: selected ? 1.5 : 1))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help("使用“\(theme.name)”配色")
    }
}

/// 迷你窗口：侧栏 + 三行文字 + 强调色按钮 + 角色色点。
private struct MiniWindow: View {
    let palette: Palette

    var body: some View {
        HStack(spacing: 0) {
            Rectangle().fill(palette.panel).overlay(Rectangle().fill(palette.base).opacity(0.5)).frame(width: 18)
            VStack(alignment: .leading, spacing: 5) {
                ForEach(0..<3, id: \.self) { i in
                    HStack(spacing: 4) {
                        Capsule().fill(palette.role(i)).frame(width: 3, height: 8)
                        Capsule().fill(i == 1 ? palette.text : palette.text2.opacity(0.6))
                            .frame(width: CGFloat(44 - i * 8), height: 4)
                    }
                }
                Spacer(minLength: 0)
                Capsule().fill(palette.accent).frame(width: 28, height: 8)
            }
            .padding(6)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(palette.base)
        }
        .clipShape(RoundedRectangle(cornerRadius: 7))
        .overlay(RoundedRectangle(cornerRadius: 7).strokeBorder(palette.line))
        .environment(\.colorScheme, palette.isDark ? .dark : .light)
    }
}
