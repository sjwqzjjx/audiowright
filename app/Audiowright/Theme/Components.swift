// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 卡片：圆角 + 极细描边 + 顶部微弱内高光。
struct CardStyle: ViewModifier {
    @Environment(\.palette) private var p
    var radius: CGFloat = Metrics.cardRadius
    var padding: CGFloat = 14

    func body(content: Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: radius, style: .continuous)
        content
            .padding(padding)
            .background(shape.fill(p.card))
            .overlay(shape.strokeBorder(p.line, lineWidth: 1))
            .overlay(
                shape.strokeBorder(
                    LinearGradient(colors: [p.highlight, .clear], startPoint: .top, endPoint: .center),
                    lineWidth: 1
                )
            )
    }
}

extension View {
    func awCard(radius: CGFloat = Metrics.cardRadius, padding: CGFloat = 14) -> some View {
        modifier(CardStyle(radius: radius, padding: padding))
    }
}

/// 1px 分隔线。
struct Hairline: View {
    @Environment(\.palette) private var p
    var vertical = false

    var body: some View {
        Rectangle().fill(p.line)
            .frame(width: vertical ? 1 : nil, height: vertical ? nil : 1)
    }
}

/// 快捷键徽标，如 ⌘E。
struct KeyBadge: View {
    @Environment(\.palette) private var p
    let text: String
    var onAccent = false

    var body: some View {
        Text(text)
            .font(.system(size: 10, weight: .medium, design: .rounded))
            .padding(.horizontal, 5).padding(.vertical, 2)
            .foregroundStyle(onAccent ? p.onPrimary.opacity(0.6) : p.text3)
            .background(
                RoundedRectangle(cornerRadius: 4)
                    .fill(onAccent ? p.onPrimary.opacity(0.1) : p.hover)
            )
    }
}

/// 细进度条。
struct ProgressBar: View {
    @Environment(\.palette) private var p
    let value: Double
    var tint: Color? = nil
    var height: CGFloat = 4

    var body: some View {
        GeometryReader { geo in
            ZStack(alignment: .leading) {
                Capsule().fill(p.hover)
                Capsule().fill(tint ?? p.accent)
                    .frame(width: geo.size.width * max(0, min(1, value)))
            }
        }
        .frame(height: height)
        .animation(.easeOut(duration: 0.3), value: value)
    }
}

/// 主按钮：炭灰里是白底黑字（浅色是黑底白字），其他配色用强调色填充。
struct PrimaryButtonStyle: ButtonStyle {
    @Environment(\.palette) private var p
    @Environment(\.isEnabled) private var enabled
    var height: CGFloat = 30

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.system(size: 13, weight: .semibold))
            .foregroundStyle(p.onPrimary)
            .padding(.horizontal, 12).frame(height: height)
            .background(
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .fill(p.primary.opacity(configuration.isPressed ? 0.82 : 1))
            )
            .opacity(enabled ? 1 : 0.45)
    }
}

/// 次按钮：深灰底 + 细描边。
struct GhostButtonStyle: ButtonStyle {
    @Environment(\.palette) private var p
    @Environment(\.isEnabled) private var enabled
    var capsule = false
    var height: CGFloat = 30
    var hPadding: CGFloat = 12

    func makeBody(configuration: Configuration) -> some View {
        let shape = RoundedRectangle(cornerRadius: capsule ? height / 2 : 8, style: .continuous)
        configuration.label
            .font(.system(size: 12.5, weight: .medium))
            .foregroundStyle(p.text)
            .padding(.horizontal, capsule ? 11 : hPadding).frame(height: height)
            .background(shape.fill(configuration.isPressed ? p.hover : p.field))
            .overlay(shape.strokeBorder(p.line, lineWidth: 1))
            .opacity(enabled ? 1 : 0.45)
    }
}

/// 无底按钮：只有文字 / 图标，悬停出浅底（页头“导入”、工具条“插入”）。
struct QuietButtonStyle: ButtonStyle {
    @Environment(\.palette) private var p
    var height: CGFloat = 28

    func makeBody(configuration: Configuration) -> some View {
        QuietButtonBody(configuration: configuration, height: height)
    }

    private struct QuietButtonBody: View {
        @Environment(\.palette) private var p
        let configuration: ButtonStyleConfiguration
        let height: CGFloat
        @State private var hovering = false

        var body: some View {
            configuration.label
                .font(.system(size: 12.5, weight: .medium))
                .foregroundStyle(hovering ? p.text : p.text2)
                .padding(.horizontal, 8).frame(height: height)
                .background(RoundedRectangle(cornerRadius: 7).fill(hovering || configuration.isPressed ? p.hover : .clear))
                .contentShape(Rectangle())
                .onHover { hovering = $0 }
        }
    }
}

/// 纯图标按钮（页头、侧栏）。
struct IconButton: View {
    @Environment(\.palette) private var p
    let systemName: String
    let help: String
    var size: CGFloat = 28
    var active = false
    let action: () -> Void
    @State private var hovering = false

    var body: some View {
        Button(action: action) {
            Image(systemName: systemName)
                .font(.system(size: 13, weight: .medium))
                .foregroundStyle(hovering || active ? p.text : p.text2)
                .frame(width: size, height: size)
                .background(RoundedRectangle(cornerRadius: 7).fill(hovering || active ? p.hover : .clear))
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .help(help)
    }
}

/// 卡片标题行：图标 + 标题 + 右侧附加。
struct CardHeader<Trailing: View>: View {
    @Environment(\.palette) private var p
    let icon: String
    let title: String
    @ViewBuilder var trailing: () -> Trailing

    var body: some View {
        HStack(spacing: 8) {
            AWIcon(icon, size: 15).foregroundStyle(p.glyph)
            Text(title).font(.system(size: 13, weight: .semibold)).foregroundStyle(p.text)
            Spacer(minLength: 0)
            trailing()
        }
    }
}

extension CardHeader where Trailing == EmptyView {
    init(icon: String, title: String) {
        self.init(icon: icon, title: title) { EmptyView() }
    }
}

/// 小标签（次要文字）。
struct Caption: View {
    @Environment(\.palette) private var p
    let text: String

    var body: some View {
        Text(text).font(.system(size: 11, weight: .medium)).foregroundStyle(p.text3)
    }
}
