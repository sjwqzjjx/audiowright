// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 关闭当前模态面板的动作。弹出面板不再用系统 sheet，而是盖在主窗口上，
/// 所以 `@Environment(\.dismiss)` 不起作用，统一改用这个。
struct ModalCloser: Sendable {
    let close: @MainActor @Sendable () -> Void

    @MainActor func callAsFunction() { close() }
}

private struct ModalCloserKey: EnvironmentKey {
    static let defaultValue = ModalCloser {}
}

extension EnvironmentValues {
    var closeModal: ModalCloser {
        get { self[ModalCloserKey.self] }
        set { self[ModalCloserKey.self] = newValue }
    }
}

/// 模态层：背景变暗（主窗口本身另外做虚化），面板居中浮起，带细描边和投影。
/// 点遮罩是否关闭由 `tapToClose` 决定：向导类面板不允许误点关闭。
struct ModalLayer<Content: View>: View {
    @Environment(\.palette) private var p
    var tapToClose = false
    let onClose: () -> Void
    @ViewBuilder var content: () -> Content

    var body: some View {
        ZStack {
            Color.black.opacity(p.isDark ? 0.5 : 0.22)
                .ignoresSafeArea()
                .contentShape(Rectangle())
                .onTapGesture { if tapToClose { onClose() } }
            content()
                .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(p.elevated))
                .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(p.line))
                .shadow(color: .black.opacity(p.isDark ? 0.55 : 0.18), radius: 40, y: 18)
                .environment(\.closeModal, ModalCloser(close: { onClose() }))
                .transition(.scale(scale: 0.97).combined(with: .opacity))
        }
    }
}
