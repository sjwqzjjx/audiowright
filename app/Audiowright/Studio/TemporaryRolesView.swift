// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 审核列表里折叠的“临时称呼”，可一键让同名的合用一个角色。
struct TemporaryRolesSection<Row: View>: View {
    @Environment(\.palette) private var p
    let casting: CastingStore
    let characters: [ReviewCharacter]
    @ViewBuilder var row: (ReviewCharacter) -> Row

    var body: some View {
        if !characters.isEmpty {
            VStack(alignment: .leading, spacing: 6) {
                if !TemporaryRoles.merges(characters).isEmpty {
                    Toggle("同名称呼合用一个角色", isOn: Binding(get: { casting.sharesTitles },
                                                          set: { _ in casting.toggleSharedTitles() }))
                        .toggleStyle(.checkbox).font(.system(size: 12))
                        .help("例如各章的“少年”都用同一个角色和声音。不勾选时每场各算一个人")
                }
                DisclosureGroup("临时称呼 · \(characters.count) 个") {
                    LazyVStack(alignment: .leading, spacing: 10) {
                        ForEach(characters, id: \.name) { row($0) }
                    }
                    .padding(.top, 6)
                }
                .font(.system(size: 12)).foregroundStyle(p.text2)
            }
        }
    }
}
