// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 疑点里“新增角色…”的小表单：自己取名，性别和年龄只用来自动挑声音，可以不选。
struct NewCharacterForm: View {
    @Environment(\.palette) private var p
    let casting: CastingStore
    let risk: CastingRisk
    let onClose: () -> Void
    @State private var name = ""
    @State private var gender = Gender.unknown
    @State private var age = AgeGroup.unknown
    @State private var problem: String?
    @State private var saving = false
    @FocusState private var focused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            TextField("角色名，例如：系统", text: $name)
                .textFieldStyle(.plain).fieldBox(focused: focused).focused($focused)
                .onSubmit(add).onExitCommand(perform: onClose)
            HStack {
                Picker("性别", selection: $gender) {
                    ForEach([Gender.unknown, .male, .female], id: \.self) { Text($0.label.isEmpty ? "性别不限" : $0.label) }
                }
                Picker("年龄", selection: $age) {
                    ForEach([AgeGroup.unknown, .child, .young, .adult, .elder], id: \.self) {
                        Text($0.label.isEmpty ? "年龄不限" : $0.label)
                    }
                }
            }
            .labelsHidden().help("用来自动挑声音；应用后可以在角色列表里换")
            if let problem { Text(problem).foregroundStyle(p.red).fixedSize(horizontal: false, vertical: true) }
            HStack {
                Button("添加并改为此角色", action: add)
                    .disabled(saving || name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                Button("取消", action: onClose)
            }
        }
        .onAppear { focused = true }
    }

    private func add() {
        guard !saving else { return }
        saving = true
        Task {
            problem = await casting.addSpeaker(name, gender: gender, age: age, for: risk)
            saving = false
            if problem == nil { onClose() }
        }
    }
}
