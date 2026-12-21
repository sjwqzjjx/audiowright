// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AppKit
import SwiftUI

/// 设置面板：盖在主窗口上的模态面板（⌘, / 侧栏“设置”打开，Esc 或右上角 × 关闭）。
/// 左侧带图标的分类列表，右侧是成组的圆角卡片。
struct SettingsPanel: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p

    var body: some View {
        HStack(spacing: 0) {
            categoryList
            Hairline(vertical: true)
            VStack(spacing: 0) {
                header
                ScrollView {
                    VStack(alignment: .leading, spacing: 22) { content }
                        .padding(.horizontal, 22).padding(.top, 4).padding(.bottom, 24)
                }
            }
        }
        .frame(width: 840, height: 640)
        .foregroundStyle(p.text)
        .tint(p.accent)
    }

    private var categoryList: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text("设置").font(.system(size: 15, weight: .bold))
                .padding(.leading, 8).frame(height: 50, alignment: .center)
            ForEach(SettingsTab.allCases) { tab in
                SidebarItem(systemIcon: tab.symbol, title: tab.title, shortcut: nil, selected: model.settingsTab == tab,
                            expanded: true) {
                    model.settingsTab = tab
                }
            }
            Spacer()
        }
        .padding(.horizontal, 10).padding(.top, 4)
        .frame(width: 200)
    }

    private var header: some View {
        HStack {
            Text(model.settingsTab.title).font(.system(size: 15, weight: .bold))
            Spacer()
            Button { model.showSettings = false } label: {
                Image(systemName: "xmark").font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(p.text2).frame(width: 28, height: 28).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .keyboardShortcut(.cancelAction)
            .help("关闭（Esc）")
        }
        .padding(.leading, 22).padding(.trailing, 12).frame(height: 50)
    }

    @ViewBuilder private var content: some View {
        switch model.settingsTab {
        case .general: GeneralSettings()
        case .appearance: AppearanceSettings()
        case .models: ModelSettings()
        case .casting: CastingSettings()
        case .storage: StorageSettings()
        case .cloud: CloudSettings()
        case .about: AboutSettings()
        }
    }
}

/// 设置里的一组：卡片外是小标题和灰色说明，卡片里是一行行设置。
struct SettingsSection<Content: View>: View {
    @Environment(\.palette) private var p
    let title: String
    var note: String?
    @ViewBuilder var content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            VStack(alignment: .leading, spacing: 4) {
                Text(title).font(.system(size: 13, weight: .semibold))
                if let note {
                    Text(note).font(.system(size: 12)).foregroundStyle(p.text3).fixedSize(horizontal: false, vertical: true)
                }
            }
            .padding(.leading, 2)
            VStack(alignment: .leading, spacing: 12) { content() }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 16).padding(.vertical, 14)
                .background(RoundedRectangle(cornerRadius: 10, style: .continuous).fill(p.card))
                .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(p.line))
        }
    }
}

/// 一行设置：左边标题 + 灰色说明，右边控件。
struct SettingsRow<Control: View>: View {
    @Environment(\.palette) private var p
    let title: String
    var detail: String?
    @ViewBuilder var control: () -> Control

    var body: some View {
        HStack(alignment: .center, spacing: 16) {
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(.system(size: 13, weight: .medium))
                if let detail {
                    Text(detail).font(.system(size: 11.5)).foregroundStyle(p.text3).fixedSize(horizontal: false, vertical: true)
                }
            }
            Spacer(minLength: 12)
            control()
        }
        .frame(minHeight: 30)
    }
}

/// 路径行：等宽路径 + “更改…”（选目录）+ 在访达中显示。
struct PathRow: View {
    @Environment(\.palette) private var p
    let path: String
    let onChange: (URL) -> Void

    var body: some View {
        HStack(spacing: 8) {
            Text(path).font(.system(size: 12, design: .monospaced)).foregroundStyle(p.text2)
                .lineLimit(1).truncationMode(.middle)
                .padding(.horizontal, 10).frame(maxWidth: .infinity, minHeight: 30, alignment: .leading)
                .background(RoundedRectangle(cornerRadius: 8).fill(p.field))
                .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(p.line))
                .help(path)
            Button("更改…", action: choose).buttonStyle(GhostButtonStyle())
            Button { reveal() } label: { Image(systemName: "arrow.up.forward.app") }
                .buttonStyle(GhostButtonStyle(hPadding: 9)).help("在访达中显示")
        }
    }

    private func choose() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.canCreateDirectories = true
        panel.prompt = "选这里"
        panel.directoryURL = URL(fileURLWithPath: path)
        if panel.runModal() == .OK, let url = panel.url { onChange(url) }
    }

    private func reveal() {
        let url = URL(fileURLWithPath: path)
        try? FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        NSWorkspace.shared.activateFileViewerSelecting([url])
    }
}
