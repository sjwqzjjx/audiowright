// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 导航项右侧的小标记：失败数（红点）或渲染进度。
enum RailBadge: Equatable {
    case alert(Int)
    case progress(Int)
}

/// 侧栏的一项：图标 + 文字；选中是圆角浅底 + 加粗。收起时只剩图标，悬停浮出名称。
struct SidebarItem: View {
    @Environment(\.palette) private var p
    @Environment(\.isEnabled) private var enabled
    let icon: String?
    let systemIcon: String?
    let title: String
    let shortcut: String?
    var badge: RailBadge?
    var dot: Color?
    var selected = false
    let expanded: Bool
    let action: () -> Void
    @State private var hovering = false

    init(icon: String, title: String, shortcut: String?, badge: RailBadge? = nil, selected: Bool = false,
         expanded: Bool, action: @escaping () -> Void) {
        self.icon = icon
        self.systemIcon = nil
        self.title = title
        self.shortcut = shortcut
        self.badge = badge
        self.selected = selected
        self.expanded = expanded
        self.action = action
    }

    init(systemIcon: String, title: String, shortcut: String?, dot: Color? = nil, selected: Bool = false,
         expanded: Bool, action: @escaping () -> Void) {
        self.icon = nil
        self.systemIcon = systemIcon
        self.title = title
        self.shortcut = shortcut
        self.dot = dot
        self.selected = selected
        self.expanded = expanded
        self.action = action
    }

    var body: some View {
        Button(action: action) {
            HStack(spacing: 9) {
                glyph.overlay(alignment: .topTrailing) { if !expanded { collapsedDot } }
                if expanded {
                    Text(title).font(.system(size: 13, weight: selected ? .semibold : .regular))
                        .lineLimit(1)
                    Spacer(minLength: 4)
                    trailing
                }
            }
            .foregroundStyle(foreground)
            .padding(.horizontal, expanded ? 9 : 0)
            .frame(width: expanded ? nil : 36, height: 30)
            .frame(maxWidth: expanded ? .infinity : nil, alignment: .leading)
            .background(
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .fill(selected ? p.selFill : (hovering && enabled ? p.hover : .clear))
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .frame(maxWidth: .infinity, alignment: expanded ? .leading : .center)
        .overlay(alignment: .leading) { if !expanded && hovering { hoverTip } }
        .zIndex(hovering ? 1 : 0)
        .onHover { hovering = $0 }
        .help(expanded ? (shortcut.map { "\(title)（\($0)）" } ?? title) : "")
        .accessibilityLabel(title)
        .animation(.easeOut(duration: 0.12), value: hovering)
    }

    private var foreground: Color {
        if !enabled { return p.text3.opacity(0.6) }
        return selected ? p.selText : (hovering ? p.text : p.text2)
    }

    @ViewBuilder private var glyph: some View {
        if let icon {
            AWIcon(icon, size: 16)
        } else if let systemIcon {
            Image(systemName: systemIcon).font(.system(size: 13, weight: .medium))
                .frame(width: 16, height: 16)
        }
    }

    /// 收起时角标退化为小圆点。
    @ViewBuilder private var collapsedDot: some View {
        if case .alert = badge {
            Circle().fill(p.red).frame(width: 7, height: 7).offset(x: 3, y: -3)
        } else if let dot {
            Circle().fill(dot).frame(width: 6, height: 6).offset(x: 3, y: -2)
        }
    }

    @ViewBuilder private var trailing: some View {
        switch badge {
        case .alert(let n):
            Text("\(n)").font(.system(size: 10.5, weight: .semibold).monospacedDigit())
                .foregroundStyle(.white)
                .frame(minWidth: 16, minHeight: 16)
                .background(Capsule().fill(p.red))
        case .progress(let pct):
            Text("\(pct)%").font(.system(size: 11).monospacedDigit()).foregroundStyle(p.amber)
        case nil:
            HStack(spacing: 5) {
                if let dot { Circle().fill(dot).frame(width: 6, height: 6) }
                if let shortcut, hovering || dot != nil {
                    Text(shortcut).font(.system(size: 10.5).monospacedDigit()).foregroundStyle(p.text3)
                }
            }
        }
    }

    /// 收起状态的即时提示：浮在按钮右侧，带快捷键。
    private var hoverTip: some View {
        HStack(spacing: 8) {
            Text(title).font(.system(size: 12, weight: .medium)).foregroundStyle(p.text)
            if let shortcut {
                Text(shortcut).font(.system(size: 10.5).monospacedDigit()).foregroundStyle(p.text3)
            }
        }
        .padding(.horizontal, 10).frame(height: 28)
        .background(RoundedRectangle(cornerRadius: 8).fill(p.elevated))
        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(p.line))
        .shadow(color: .black.opacity(p.isDark ? 0.4 : 0.1), radius: 8, y: 2)
        .fixedSize()
        .offset(x: 50)
        .allowsHitTesting(false)
        .transition(.opacity.combined(with: .offset(x: -4)))
    }
}
