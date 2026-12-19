// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 书架列表视图 / “最近打开”的一行：图标块、书名、作者、标签胶囊、上次打开、章数、状态、… 菜单。
struct BookListRow: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let item: RecentProject
    let missing: Bool
    @State private var hovering = false

    var body: some View {
        HStack(spacing: 12) {
            AWIcon("book-cover", size: 15).foregroundStyle(missing ? p.text3 : p.text2)
                .frame(width: 30, height: 30)
                .background(RoundedRectangle(cornerRadius: 8).fill(p.hover))
            HStack(spacing: 8) {
                Text(item.title).font(.system(size: 13, weight: .semibold)).lineLimit(1)
                    .foregroundStyle(missing ? p.text3 : p.text)
                Text(item.author ?? "").font(.system(size: 12)).foregroundStyle(p.text3).lineLimit(1)
            }
            Spacer(minLength: 12)
            tag.frame(width: 84, alignment: .leading)
            meta("calendar", Format.relative(item.lastOpened)).frame(width: 110, alignment: .leading)
            meta("text.book.closed", item.chaptersLabel).frame(width: 110, alignment: .leading)
            Text(missing ? "找不到" : item.statusLabel).font(.system(size: 12).monospacedDigit())
                .foregroundStyle(missing ? p.red : (item.progress > 0 && item.progress < 1 ? p.amber : p.text2))
                .lineLimit(1).frame(width: 96, alignment: .leading)
            moreMenu
        }
        .padding(.horizontal, 10).frame(height: 48)
        .background(RoundedRectangle(cornerRadius: 9, style: .continuous).fill(hovering ? p.hover : .clear))
        .contentShape(Rectangle())
        .onTapGesture { if !missing { model.openFromShelf(item) } }
        .onHover { hovering = $0 }
        .help(missing ? "找不到这个项目（外置盘未连接？）：\(item.path)" : "打开《\(item.title)》")
        .contextMenu { ShelfMenuItems(item: item, missing: missing) }
    }

    private var tag: some View {
        HStack(spacing: 4) {
            Image(systemName: "tag").font(.system(size: 9.5))
            Text(item.languageLabel)
        }
        .font(.system(size: 11)).foregroundStyle(p.text3)
        .padding(.horizontal, 7).frame(height: 20)
        .background(Capsule().fill(p.hover))
        .overlay(Capsule().strokeBorder(p.line))
    }

    private func meta(_ symbol: String, _ text: String) -> some View {
        HStack(spacing: 5) {
            Image(systemName: symbol).font(.system(size: 11)).foregroundStyle(p.text3)
            Text(text).font(.system(size: 12).monospacedDigit()).foregroundStyle(p.text2).lineLimit(1)
        }
    }

    private var moreMenu: some View {
        Menu { ShelfMenuItems(item: item, missing: missing) } label: {
            Image(systemName: "ellipsis").font(.system(size: 12, weight: .semibold))
                .foregroundStyle(hovering ? p.text2 : p.text3)
                .frame(width: 26, height: 26).contentShape(Rectangle())
        }
        .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
        .help("更多")
    }
}
