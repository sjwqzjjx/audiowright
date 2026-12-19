// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 自绘分段选择器（和编辑器“文本 | 时间线”同款）。
struct SegmentPicker<Value: Hashable>: View {
    @Environment(\.palette) private var p
    let options: [Value]
    @Binding var selection: Value
    let label: (Value) -> String
    var icon: ((Value) -> String?)? = nil
    var count: ((Value) -> Int?)? = nil

    var body: some View {
        HStack(spacing: 2) {
            ForEach(options, id: \.self) { option in
                let on = option == selection
                Button { selection = option } label: {
                    HStack(spacing: 6) {
                        if let name = icon?(option) { AWIcon(name, size: 14) }
                        Text(label(option)).font(.system(size: 12.5, weight: on ? .semibold : .regular))
                            .lineLimit(1).fixedSize()
                        if let n = count?(option) {
                            Text("\(n)").font(.system(size: 11).monospacedDigit())
                                .foregroundStyle(on ? p.selText : p.text3)
                        }
                    }
                    .foregroundStyle(on ? p.selText : p.text2)
                    .padding(.horizontal, 12).frame(height: 26)
                    .background(RoundedRectangle(cornerRadius: 7).fill(on ? p.selFill : .clear))
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }
        }
        .padding(2)
        .background(RoundedRectangle(cornerRadius: 9).fill(p.field))
        .overlay(RoundedRectangle(cornerRadius: 9).strokeBorder(p.line))
    }
}

/// 可选中的小胶囊（情绪、风格标签等）。
struct Chip: View {
    @Environment(\.palette) private var p
    let title: String
    var icon: String?
    var selected = false
    var action: (() -> Void)?

    var body: some View {
        let label = HStack(spacing: 4) {
            if let icon { AWIcon(icon, size: 12) }
            Text(title).lineLimit(1).fixedSize()
        }
        .font(.system(size: 12, weight: selected ? .semibold : .regular))
        .foregroundStyle(selected ? p.selText : p.text2)
        .padding(.horizontal, 9).frame(height: 26)
        .background(Capsule().fill(selected ? p.selFill : p.hover))
        .overlay(Capsule().strokeBorder(selected ? p.selText.opacity(0.3) : p.line))
        .contentShape(Capsule())

        if let action {
            Button(action: action) { label }.buttonStyle(.plain)
        } else {
            label
        }
    }
}

/// 下拉框外观的菜单。
struct MenuField: View {
    @Environment(\.palette) private var p
    let title: String
    let options: [String]
    var height: CGFloat = 32
    let onSelect: (String) -> Void

    var body: some View {
        Menu {
            ForEach(options, id: \.self) { name in Button(name) { onSelect(name) } }
        } label: {
            HStack(spacing: 8) {
                Text(title).font(.system(size: 13, weight: .medium)).lineLimit(1)
                Spacer(minLength: 4)
                Image(systemName: "chevron.down").font(.system(size: 9, weight: .semibold))
                    .foregroundStyle(p.text3)
            }
            .foregroundStyle(p.text)
            .padding(.horizontal, 10).frame(height: height)
            .background(RoundedRectangle(cornerRadius: 8).fill(p.field))
            .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(p.line))
            .contentShape(Rectangle())
        }
        .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden)
    }
}

/// 圆形试听按钮：试听中显示跳动的波形。状态由调用方给出。
struct AuditionButton: View {
    @Environment(\.palette) private var p
    let isPlaying: Bool
    var size: CGFloat = 30
    var help = "试听"
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Group {
                if isPlaying {
                    Image(systemName: "waveform").symbolEffect(.variableColor.iterative, isActive: true)
                        .font(.system(size: size * 0.42, weight: .bold))
                } else {
                    AWIcon("preview-play", size: size * 0.5)
                }
            }
            .foregroundStyle(isPlaying ? p.onPrimary : p.text)
            .frame(width: size, height: size)
            .background(Circle().fill(isPlaying ? p.primary : p.glyphFill))
        }
        .buttonStyle(.plain)
        .help(isPlaying ? "停止试听" : help)
    }
}

/// 输入框外观。
struct FieldBox: ViewModifier {
    @Environment(\.palette) private var p
    var focused = false

    func body(content: Content) -> some View {
        content
            .textFieldStyle(.plain).font(.system(size: 13))
            .padding(.horizontal, 10).frame(minHeight: 32)
            .background(RoundedRectangle(cornerRadius: 8).fill(p.field))
            .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(focused ? p.text3 : p.line))
    }
}

extension View {
    func fieldBox(focused: Bool = false) -> some View { modifier(FieldBox(focused: focused)) }
}

/// 表单里“标签在上、控件在下”的一格。
struct LabeledField<Content: View>: View {
    @Environment(\.palette) private var p
    let label: String
    @ViewBuilder var content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            Text(label).font(.system(size: 11.5, weight: .medium)).foregroundStyle(p.text2)
            content()
        }
    }
}

/// 开关：自绘，开启时是强调色（炭灰里是青绿），窗口失焦也不变灰。
struct AWSwitchStyle: ToggleStyle {
    func makeBody(configuration: Configuration) -> some View {
        AWSwitch(configuration: configuration)
    }

    private struct AWSwitch: View {
        @Environment(\.palette) private var p
        @Environment(\.isEnabled) private var enabled
        let configuration: ToggleStyleConfiguration

        var body: some View {
            HStack(spacing: 8) {
                configuration.label
                Capsule()
                    .fill(configuration.isOn ? p.accent : p.text3.opacity(0.35))
                    .frame(width: 34, height: 20)
                    .overlay(alignment: configuration.isOn ? .trailing : .leading) {
                        Circle().fill(.white).padding(2).shadow(color: .black.opacity(0.2), radius: 1, y: 1)
                    }
                    .opacity(enabled ? 1 : 0.5)
                    .onTapGesture {
                        withAnimation(.easeOut(duration: 0.15)) { configuration.isOn.toggle() }
                    }
            }
        }
    }
}
