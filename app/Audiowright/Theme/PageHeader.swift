// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 每页自己的页头（替代原来横贯全窗口的顶栏）：大号加粗标题 + 灰色计数，右侧放工具。
/// 和红绿灯同高，空白处可以拖动窗口。
struct PageHeader<Trailing: View>: View {
    @Environment(\.palette) private var p
    let title: String
    var count: String?
    @ViewBuilder var trailing: () -> Trailing

    var body: some View {
        HStack(spacing: 8) {
            Text(title).font(.system(size: 17, weight: .bold))
            if let count {
                Text(count).font(.system(size: 12)).foregroundStyle(p.text3)
                    .padding(.top, 2)
            }
            Spacer(minLength: 12)
            trailing()
            QueueButton()
        }
        .padding(.horizontal, 18)
        .frame(height: Metrics.headerHeight)
        .modifier(WindowDragArea())
    }
}

struct QueueButton: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p

    var body: some View {
        Button { model.showQueue.toggle() } label: {
            HStack(spacing: 5) {
                AWIcon("render-queue", size: 16)
                if let renderer = model.renderer {
                    if renderer.failed > 0 {
                        Text("\(renderer.failed)").foregroundStyle(p.red)
                    } else if renderer.queued > renderer.ready {
                        Text(Format.percent(renderer.fraction)).foregroundStyle(p.text2)
                    }
                }
            }
            .font(.system(size: 12).monospacedDigit())
            .fixedSize()
        }
        .buttonStyle(QuietButtonStyle())
        .keyboardShortcut("4", modifiers: .command)
        .accessibilityLabel("渲染队列")
        .help("渲染队列（⌘4）")
    }
}

/// 页头里的搜索框。
struct HeaderSearchField: View {
    @Environment(\.palette) private var p
    let prompt: String
    @Binding var text: String
    var width: CGFloat = 230
    var shortcut: KeyEquivalent?
    @FocusState private var focused: Bool

    var body: some View {
        HStack(spacing: 7) {
            Image(systemName: "magnifyingglass").font(.system(size: 11.5)).foregroundStyle(p.text3)
            TextField(prompt, text: $text).textFieldStyle(.plain).font(.system(size: 12.5)).focused($focused)
            if !text.isEmpty {
                Button { text = "" } label: { Image(systemName: "xmark.circle.fill").foregroundStyle(p.text3) }
                    .buttonStyle(.plain).help("清空搜索")
            } else if let shortcut {
                KeyBadge(text: "⌘" + String(shortcut.character).uppercased())
            }
        }
        .padding(.horizontal, 9).frame(width: width, height: 30)
        .background(RoundedRectangle(cornerRadius: 8).fill(p.field))
        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(focused ? p.text3 : p.line))
        .background {
            if let shortcut {
                Button("") { focused = true }.keyboardShortcut(shortcut, modifiers: .command).hidden()
            }
        }
    }
}

/// 页头里的下拉框：深灰底 + 当前值 + ⌄。
struct HeaderMenu: View {
    @Environment(\.palette) private var p
    let title: String
    let options: [String]
    let onSelect: (String) -> Void

    var body: some View {
        Menu {
            ForEach(options, id: \.self) { name in Button(name) { onSelect(name) } }
        } label: {
            HStack(spacing: 6) {
                Text(title).font(.system(size: 12.5)).lineLimit(1)
                Image(systemName: "chevron.down").font(.system(size: 9, weight: .semibold)).foregroundStyle(p.text3)
            }
            .foregroundStyle(p.text2)
            .padding(.horizontal, 10).frame(height: 30)
            .background(RoundedRectangle(cornerRadius: 8).fill(p.field))
            .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(p.line))
            .contentShape(Rectangle())
        }
        .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
    }
}

/// 方形图标按钮（排序、视图切换），带底色，选中时更亮。
struct SquareIconButton: View {
    @Environment(\.palette) private var p
    let systemName: String
    let help: String
    var on = false
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: systemName).font(.system(size: 12, weight: .medium))
                .foregroundStyle(on ? p.text : p.text2)
                .frame(width: 30, height: 30)
                .background(RoundedRectangle(cornerRadius: 8).fill(on ? p.selFill : p.field))
                .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(p.line))
        }
        .buttonStyle(.plain)
        .help(help)
    }
}

/// “列表 | 网格”切换：两个方形按钮拼在一起。
struct LayoutToggle: View {
    @Environment(\.palette) private var p
    @Binding var layout: ShelfLayout

    var body: some View {
        HStack(spacing: 0) {
            ForEach(ShelfLayout.allCases) { option in
                let on = layout == option
                Button { layout = option } label: {
                    Image(systemName: option.symbol).font(.system(size: 12, weight: .medium))
                        .foregroundStyle(on ? p.text : p.text3)
                        .frame(width: 30, height: 28)
                        .background(RoundedRectangle(cornerRadius: 6).fill(on ? p.selFill : .clear))
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .help("\(option.title)视图")
            }
        }
        .padding(1)
        .background(RoundedRectangle(cornerRadius: 8).fill(p.field))
        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(p.line))
    }
}

/// 白色主按钮外观的“新建”菜单。
struct PrimaryMenu<Items: View>: View {
    @Environment(\.palette) private var p
    let title: String
    let systemImage: String
    @ViewBuilder var items: () -> Items

    var body: some View {
        Menu { items() } label: {
            HStack(spacing: 6) {
                Image(systemName: systemImage).font(.system(size: 12, weight: .semibold))
                Text(title).font(.system(size: 13, weight: .semibold))
            }
            .foregroundStyle(p.onPrimary)
            .padding(.horizontal, 12).frame(height: 30)
            .background(RoundedRectangle(cornerRadius: 8, style: .continuous).fill(p.primary))
            .contentShape(Rectangle())
        }
        .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
    }
}

/// 书架显示方式。
enum ShelfLayout: String, CaseIterable, Identifiable {
    case grid, list
    var id: String { rawValue }
    var symbol: String { self == .grid ? "square.grid.2x2" : "list.bullet" }
    var title: String { self == .grid ? "网格" : "列表" }
}

/// 隐藏标题栏后，让页头 / 侧栏顶部空白处可以拖动窗口（macOS 15+）。
struct WindowDragArea: ViewModifier {
    func body(content: Content) -> some View {
        if #available(macOS 15.0, *) {
            content.background(Color.clear.contentShape(Rectangle()).gesture(WindowDragGesture()))
        } else {
            content
        }
    }
}
