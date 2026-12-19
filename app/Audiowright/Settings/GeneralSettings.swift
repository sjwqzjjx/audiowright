// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 设置 · 通用：启动时打开哪页、播放时自动滚动、快捷键一览（只列 M1 有的）。
struct GeneralSettings: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p

    var body: some View {
        @Bindable var settings = model.settings
        SettingsSection(title: "通用") {
            SettingsRow(title: "启动时", detail: "首次启动总是打开书架") {
                SegmentPicker(options: [false, true], selection: $settings.launchToShelf,
                              label: { $0 ? "打开书架" : "回到上次的页面" })
            }
        }
        SettingsSection(title: "播放", note: "播放下一步接入；这里的设置届时生效。") {
            SettingsRow(title: "播放时列表自动滚动跟随") {
                Toggle("", isOn: $settings.autoScroll).labelsHidden().toggleStyle(AWSwitchStyle())
            }
        }
        SettingsSection(title: "快捷键一览") { ShortcutGrid() }
    }
}

/// 常用快捷键表。
private struct ShortcutGrid: View {
    @Environment(\.palette) private var p
    private let items: [(String, String)] = [
        ("⌘1 / ⌘3", "书架 / 制作"), ("⌘4", "渲染队列"), ("⌘0", "收起导航栏"),
        ("⌘I", "导入书稿"), ("⌘G", "生成有声书（全书排队）"), ("⌘,", "设置"),
        ("⌘R", "重新合成当前句"), ("⇧⌘R", "当前句换一版"), ("⌘↩", "展开 / 收起当前句"),
        ("⇧⌘L", "切换深浅色"), ("⌥⌘I", "显示 / 隐藏检查器"), ("⌘F", "搜索"),
    ]

    var body: some View {
        LazyVGrid(columns: [GridItem(.flexible()), GridItem(.flexible())], alignment: .leading, spacing: 8) {
            ForEach(items, id: \.0) { item in
                HStack(spacing: 8) {
                    KeyBadge(text: item.0)
                    Text(item.1).font(.system(size: 12)).foregroundStyle(p.text2)
                }
            }
        }
    }
}
