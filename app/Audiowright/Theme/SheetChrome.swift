// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI
import UniformTypeIdentifiers

/// 弹出面板的统一外框：标题区 + 可选步骤条 + 内容 + 底部操作区。Esc 或右上角 × 关闭。
/// 面板本身的深灰底、细描边和投影由 ModalLayer 提供。
struct SheetChrome<Content: View, Footer: View>: View {
    @Environment(\.palette) private var p
    @Environment(\.closeModal) private var dismiss
    let icon: String
    let title: String
    let subtitle: String
    var steps: [String] = []
    var step = 0
    var width: CGFloat = 860
    var height: CGFloat = 640
    @ViewBuilder var content: () -> Content
    @ViewBuilder var footer: () -> Footer

    var body: some View {
        VStack(spacing: 0) {
            header.padding(.leading, 22).padding(.trailing, 12).padding(.top, 16).padding(.bottom, 14)
            if !steps.isEmpty {
                StepIndicator(steps: steps, current: step).padding(.horizontal, 22).padding(.bottom, 14)
            }
            Hairline()
            content().frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
            Hairline()
            HStack(spacing: 10) { footer() }
                .padding(.horizontal, 22).frame(height: 58)
        }
        .frame(width: width, height: height)
        .foregroundStyle(p.text)
        .tint(p.accent)
        .focusEffectDisabled()
    }

    private var header: some View {
        HStack(alignment: .top, spacing: 10) {
            AWIcon(icon, size: 17).foregroundStyle(p.glyph).padding(.top, 2)
            VStack(alignment: .leading, spacing: 3) {
                Text(title).font(.system(size: 16, weight: .bold))
                Text(subtitle).font(.system(size: 12)).foregroundStyle(p.text3)
            }
            Spacer()
            Button { dismiss() } label: {
                Image(systemName: "xmark").font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(p.text2).frame(width: 28, height: 28).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .keyboardShortcut(.cancelAction)
            .help("关闭（Esc）")
        }
    }
}

/// 步骤条：① 已完成打勾，当前步高亮。
struct StepIndicator: View {
    @Environment(\.palette) private var p
    let steps: [String]
    let current: Int

    var body: some View {
        HStack(spacing: 10) {
            ForEach(Array(steps.enumerated()), id: \.offset) { index, title in
                if index > 0 { Hairline().frame(maxWidth: .infinity) }
                item(index: index, title: title)
            }
        }
    }

    private func item(index: Int, title: String) -> some View {
        let done = index < current
        let on = index == current
        return HStack(spacing: 8) {
            ZStack {
                RoundedRectangle(cornerRadius: 6).fill(on ? p.primary : (done ? p.green.opacity(0.16) : p.hover))
                if done {
                    Image(systemName: "checkmark").font(.system(size: 10, weight: .bold)).foregroundStyle(p.green)
                } else {
                    Text("\(index + 1)").font(.system(size: 11, weight: .bold).monospacedDigit())
                        .foregroundStyle(on ? p.onPrimary : p.text3)
                }
            }
            .frame(width: 20, height: 20)
            Text(title).font(.system(size: 12.5, weight: on ? .semibold : .regular))
                .foregroundStyle(on ? p.text : (done ? p.green : p.text3))
                .lineLimit(1).fixedSize()
        }
    }
}

/// 虚线拖放区：接受文件拖入或“选择文件…”，回调文件 URL。
struct DropZone: View {
    @Environment(\.palette) private var p
    let icon: String
    let title: String
    let detail: String
    var buttonTitle = "选择文件…"
    var allowed: [UTType] = [.item]
    let onFiles: ([URL]) -> Void
    @State private var targeted = false
    @State private var importing = false

    var body: some View {
        VStack(spacing: 10) {
            AWIcon(icon, size: 26).foregroundStyle(p.glyph)
                .frame(width: 52, height: 52)
                .background(RoundedRectangle(cornerRadius: 14).fill(p.glyphFill))
            Text(targeted ? "松开即可添加" : title).font(.system(size: 15, weight: .semibold))
            Text(detail).font(.system(size: 12)).foregroundStyle(p.text2).multilineTextAlignment(.center)
            Button(buttonTitle) { importing = true }.buttonStyle(GhostButtonStyle())
        }
        .padding(20)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(RoundedRectangle(cornerRadius: 14).fill(targeted ? p.selFill : p.hover.opacity(0.5)))
        .overlay(
            RoundedRectangle(cornerRadius: 14)
                .strokeBorder(targeted ? p.text2 : p.text3.opacity(0.45), style: StrokeStyle(lineWidth: 1.2, dash: [6, 5]))
        )
        .dropDestination(for: URL.self) { urls, _ in
            onFiles(urls)
            return !urls.isEmpty
        } isTargeted: { targeted = $0 }
        .fileImporter(isPresented: $importing, allowedContentTypes: allowed, allowsMultipleSelection: false) { result in
            if case .success(let urls) = result { onFiles(urls) }
        }
        .animation(.easeOut(duration: 0.15), value: targeted)
    }
}
