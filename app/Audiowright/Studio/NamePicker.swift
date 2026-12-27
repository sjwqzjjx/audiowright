// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 选人列表里的一项。
struct NameChoice: Identifiable, Equatable {
    let id: String
    let name: String
    /// 名字后面的灰色小字，用来分清同名的人。
    var detail = ""

    /// 名字以搜索词开头的排前面，其余保持原来的顺序。
    static func matching(_ text: String, in all: [NameChoice]) -> [NameChoice] {
        let key = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !key.isEmpty else { return all }
        let hits = all.filter { $0.name.localizedCaseInsensitiveContains(key) }
        let first = hits.filter { $0.name.lowercased().hasPrefix(key.lowercased()) }
        return first + hits.filter { !$0.name.lowercased().hasPrefix(key.lowercased()) }
    }

    /// 台词多的在前；旁白最前。
    static func characters(_ all: [CharacterInfo]) -> [NameChoice] {
        all.sorted { ($0.isNarrator ? 1 : 0, $0.lineCount) > ($1.isNarrator ? 1 : 0, $1.lineCount) }
            .map { NameChoice(id: String($0.id), name: $0.name, detail: $0.isNarrator ? "" : "\($0.lineCount) 句") }
    }
}

/// 可搜索的选人列表。一本书可能有上千个角色，用系统菜单会把每一项都先建出来，界面随之卡住。
struct NameList: View {
    @Environment(\.palette) private var p
    let choices: [NameChoice]
    var current: String?
    let pick: (NameChoice) -> Void
    @State private var text = ""
    @FocusState private var focused: Bool

    var body: some View {
        let found = NameChoice.matching(text, in: choices)
        VStack(alignment: .leading, spacing: 6) {
            TextField("搜索名字", text: $text).textFieldStyle(.plain).fieldBox(focused: focused).focused($focused)
                .onSubmit {
                    // 没输入就按回车不算选人，免得误改
                    if !text.trimmingCharacters(in: .whitespaces).isEmpty, let first = found.first { pick(first) }
                }
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(found) { c in
                        Button { pick(c) } label: {
                            HStack(spacing: 6) {
                                Image(systemName: "checkmark").font(.system(size: 9, weight: .bold))
                                    .opacity(c.id == current ? 1 : 0)
                                Text(c.name).font(.system(size: 12.5)).lineLimit(1)
                                Spacer(minLength: 8)
                                Text(c.detail).font(.system(size: 11).monospacedDigit()).foregroundStyle(p.text3).lineLimit(1)
                            }
                            .frame(height: 26).contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                    }
                    if found.isEmpty { Text("没有这个名字").font(.system(size: 12)).foregroundStyle(p.text3).padding(6) }
                }
            }
            .frame(height: min(300, CGFloat(max(1, found.count)) * 26))
        }
        .padding(10).frame(width: 260)
        .onAppear { focused = true }
    }
}

/// 点开才列出名字的按钮，代替项目很多的下拉菜单。
struct NamePickButton: View {
    @Environment(\.palette) private var p
    let title: String
    var current: String?
    /// 打开时才取，平时不占用刷新界面的时间。
    let choices: () -> [NameChoice]
    let pick: (NameChoice) -> Void
    @State private var open = false

    var body: some View {
        Button { open = true } label: {
            HStack(spacing: 4) {
                Text(title).lineLimit(1)
                Image(systemName: "chevron.down").font(.system(size: 8, weight: .semibold)).foregroundStyle(p.text3)
            }
        }
        .popover(isPresented: $open, arrowEdge: .bottom) {
            NameList(choices: choices(), current: current) { c in
                open = false
                pick(c)
            }
        }
    }
}

/// 选一个角色，或不指定（`none` 是不指定时显示的字）。
struct RolePicker: View {
    let label: String
    let none: String
    let roles: [CharacterInfo]
    @Binding var selection: Int64?

    var body: some View {
        HStack(spacing: 6) {
            Text(label)
            NamePickButton(title: roles.first { $0.id == selection }?.name ?? none, current: selection.map(String.init) ?? "",
                           choices: { [NameChoice(id: "", name: none)] + NameChoice.characters(roles) }) { selection = Int64($0.id) }
        }
    }
}
