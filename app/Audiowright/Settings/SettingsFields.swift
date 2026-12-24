// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 设置里的单行输入框（固定宽度，和下拉框同样的外框）。
struct SettingsTextField: View {
    let placeholder: String
    @Binding var text: String
    var width: CGFloat = 300

    var body: some View {
        TextField(placeholder, text: $text)
            .textFieldStyle(.plain).font(.system(size: 12.5))
            .fieldBox()
            .frame(width: width)
    }
}

/// 一项凭据：已保存时只显示存在哪里，不回显内容；可替换、可清除。
struct SecretField: View {
    @Environment(\.palette) private var p
    let name: String
    let store: any CredentialStore
    var placeholder = "粘贴后点保存"
    var width: CGFloat = 300
    /// 保存或清除之后（例如云端设置要重启渲染器）。
    var onChange: () -> Void = {}
    @State private var draft = ""
    @State private var saved = false
    @State private var error: String?

    var body: some View {
        VStack(alignment: .trailing, spacing: 4) {
            HStack(spacing: 6) {
                SecureField(saved ? (store.isStoredInFile(name: name) ? "已保存在本机" : "已保存在钥匙串") : placeholder, text: $draft)
                    .textFieldStyle(.plain).font(.system(size: 12.5))
                    .fieldBox()
                Button("保存", action: save).buttonStyle(GhostButtonStyle(height: 28))
                    .disabled(draft.trimmingCharacters(in: .whitespaces).isEmpty)
                if saved {
                    Button("清除", action: clear).buttonStyle(GhostButtonStyle(height: 28))
                }
            }
            .frame(width: width + 110)
            if let error { Text(error).font(.system(size: 11)).foregroundStyle(p.red) }
        }
        .onAppear { saved = store.getSecret(name: name) != nil }
    }

    private func save() {
        do {
            try store.setSecret(draft, name: name)
            draft = ""
            saved = store.getSecret(name: name) != nil
            error = nil
            onChange()
        } catch {
            self.error = CoreErrorText.message(error)
        }
    }

    private func clear() {
        do {
            try store.deleteSecret(name: name)
            saved = false
            error = nil
            onChange()
        } catch is LocalCredentialStore.LeftoverError {
            saved = false
            error = LocalCredentialStore.LeftoverError().errorDescription
            onChange()
        } catch {
            self.error = CoreErrorText.message(error)
        }
    }
}
