// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 可折叠分区：⌄ 标题 + 右侧灰色附注，点标题收起 / 展开。
struct CollapsibleSection<Content: View>: View {
    @Environment(\.palette) private var p
    let title: String
    var trailing: String?
    @ViewBuilder var content: () -> Content
    @State private var open: Bool

    init(title: String, trailing: String? = nil, startsOpen: Bool = true, @ViewBuilder content: @escaping () -> Content) {
        self.title = title
        self.trailing = trailing
        self.content = content
        _open = State(initialValue: startsOpen)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Button { withAnimation(.easeOut(duration: 0.18)) { open.toggle() } } label: {
                HStack(spacing: 6) {
                    Image(systemName: "chevron.down").font(.system(size: 9, weight: .bold))
                        .foregroundStyle(p.text3)
                        .rotationEffect(.degrees(open ? 0 : -90))
                    Text(title).font(.system(size: 12.5, weight: .semibold))
                    Spacer()
                    if let trailing {
                        Text(trailing).font(.system(size: 11.5).monospacedDigit()).foregroundStyle(p.text3)
                    }
                }
                .frame(height: 30)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            if open { content().transition(.opacity) }
        }
        .padding(.top, 8).padding(.bottom, 8)
    }
}

/// 字段：小标题在上，控件在下。
struct InspectorField<Content: View>: View {
    @Environment(\.palette) private var p
    let label: String
    @ViewBuilder var content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(label).font(.system(size: 11.5, weight: .semibold)).foregroundStyle(p.text2)
            content()
        }
    }
}

/// 只读字段：和下拉框同样的外框，不可点。
struct ReadOnlyField: View {
    @Environment(\.palette) private var p
    let title: String
    var detail: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(title).font(.system(size: 13, weight: .medium)).lineLimit(1)
            if let detail { Text(detail).font(.system(size: 11)).foregroundStyle(p.text3).lineLimit(2) }
        }
        .padding(.horizontal, 10).padding(.vertical, 6)
        .frame(maxWidth: .infinity, minHeight: detail == nil ? 34 : 44, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: 8).fill(p.field))
        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(p.line))
    }
}

/// 下拉框外观的菜单：可带圆球头像和第二行说明。
struct DropdownField<Item: Hashable>: View {
    @Environment(\.palette) private var p
    let title: String
    var detail: String?
    var ball: Color?
    let items: [Item]
    /// 归到子菜单；返回 nil 的直接列在最前面。
    var group: (Item) -> String? = { _ in nil }
    let label: (Item) -> String
    let onSelect: (Item) -> Void

    private var groups: [(name: String, items: [Item])] {
        var order: [String] = []
        var found: [String: [Item]] = [:]
        for item in items {
            guard let name = group(item) else { continue }
            if found[name] == nil { order.append(name) }
            found[name, default: []].append(item)
        }
        return order.map { ($0, found[$0] ?? []) }
    }

    var body: some View {
        Menu {
            ForEach(items.filter { group($0) == nil }, id: \.self) { item in Button(label(item)) { onSelect(item) } }
            ForEach(groups, id: \.name) { entry in
                Menu(entry.name) {
                    ForEach(entry.items, id: \.self) { item in Button(label(item)) { onSelect(item) } }
                }
            }
        } label: {
            HStack(spacing: 9) {
                if let ball { VoiceBall(color: ball, size: 18) }
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).font(.system(size: 13, weight: .medium)).lineLimit(1)
                    if let detail { Text(detail).font(.system(size: 11)).foregroundStyle(p.text3).lineLimit(1) }
                }
                Spacer(minLength: 4)
                Image(systemName: "chevron.down").font(.system(size: 9, weight: .semibold)).foregroundStyle(p.text3)
            }
            .foregroundStyle(p.text)
            .padding(.horizontal, 10).frame(minHeight: detail == nil ? 34 : 44)
            .background(RoundedRectangle(cornerRadius: 8).fill(p.field))
            .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(p.line))
            .contentShape(Rectangle())
        }
        .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden)
    }
}

/// 声音的圆球头像：带高光的渐变小球。
struct VoiceBall: View {
    let color: Color
    var size: CGFloat = 18

    var body: some View {
        Circle()
            .fill(RadialGradient(colors: [color.opacity(0.55), color, color.opacity(0.7)],
                                 center: UnitPoint(x: 0.35, y: 0.3), startRadius: 0, endRadius: size * 0.7))
            .frame(width: size, height: size)
    }
}
