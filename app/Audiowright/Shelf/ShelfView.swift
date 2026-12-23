// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 书架排序方式。
enum ShelfSort: String, CaseIterable, Identifiable {
    case recent = "最近打开", title = "书名"
    var id: String { rawValue }

    func sorted(_ items: [RecentProject]) -> [RecentProject] {
        switch self {
        case .recent: items.sorted { $0.lastOpened > $1.lastOpened }
        case .title: items.sorted { $0.title.localizedStandardCompare($1.title) == .orderedAscending }
        }
    }
}

/// 书架：页头（标题 + 计数，搜索 / 排序 / 视图切换 / 新建），“继续制作”横幅，
/// 书卡片网格或列表；网格下方是“最近打开”。书架空时显示大拖放区。
struct ShelfView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    @State private var sort: ShelfSort = .recent

    private var all: [RecentProject] { model.recents.items }

    private var items: [RecentProject] {
        let q = model.shelfQuery
        return sort.sorted(all.filter {
            q.isEmpty || $0.title.localizedCaseInsensitiveContains(q) || ($0.author ?? "").localizedCaseInsensitiveContains(q)
        })
    }

    private var missingIDs: Set<UUID> {
        Set(all.filter { model.recents.isMissing($0) }.map(\.id))
    }

    var body: some View {
        @Bindable var model = model
        let missing = missingIDs
        VStack(spacing: 0) {
            PageHeader(title: "书架", count: "\(all.count) 本") {
                HeaderSearchField(prompt: "搜索书名或作者", text: $model.shelfQuery, width: 220, shortcut: "f")
                sortMenu
                LayoutToggle(layout: $model.shelfLayout)
                PrimaryMenu(title: "新建", systemImage: "plus.circle") {
                    Button("导入书籍…（⌘I）") { model.beginImport() }
                }
                .help("导入一本书（\(ImportableTypes.summary)）")
            }
            if all.isEmpty {
                emptyShelf
            } else {
                ScrollView {
                    VStack(alignment: .leading, spacing: 12) {
                        if let first = sort.sorted(all).first(where: { !missing.contains($0.id) }) {
                            sectionLabel("继续制作")
                            ContinueBanner(item: first).padding(.bottom, 10)
                        }
                        content(missing: missing)
                    }
                    .padding(.horizontal, 18).padding(.top, 4).padding(.bottom, 24)
                    .frame(maxWidth: 1320, alignment: .leading)
                    .frame(maxWidth: .infinity)
                }
            }
        }
    }

    @ViewBuilder private func content(missing: Set<UUID>) -> some View {
        switch model.shelfLayout {
        case .grid:
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 200, maximum: 260), spacing: 16)], spacing: 16) {
                ForEach(items) { BookCard(item: $0, missing: missing.contains($0.id)) }
                NewBookDropCard()
            }
            .overlay { emptyHint }
            recentList(missing: missing)
        case .list:
            VStack(spacing: 2) {
                ForEach(items) { BookListRow(item: $0, missing: missing.contains($0.id)) }
                if items.isEmpty { emptyHint.frame(height: 80) }
            }
        }
    }

    private func recentList(missing: Set<UUID>) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                sectionLabel("最近打开")
                Spacer()
                Text("\(all.count) 个项目 · 存放在本机").font(.system(size: 11.5)).foregroundStyle(p.text3)
            }
            .padding(.top, 14)
            VStack(spacing: 2) {
                ForEach(ShelfSort.recent.sorted(all).prefix(3)) { BookListRow(item: $0, missing: missing.contains($0.id)) }
            }
        }
    }

    private var sortMenu: some View {
        Menu {
            ForEach(ShelfSort.allCases) { s in
                Button { sort = s } label: {
                    if s == sort { Label(s.rawValue, systemImage: "checkmark") } else { Text(s.rawValue) }
                }
            }
        } label: {
            Image(systemName: "line.3.horizontal.decrease").font(.system(size: 12, weight: .medium))
                .foregroundStyle(p.text2)
                .frame(width: 30, height: 30)
                .background(RoundedRectangle(cornerRadius: 8).fill(p.field))
                .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(p.line))
                .contentShape(Rectangle())
        }
        .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
        .help("排序：\(sort.rawValue)")
    }

    private func sectionLabel(_ text: String) -> some View {
        Text(text).font(.system(size: 12, weight: .medium)).foregroundStyle(p.text3)
    }

    @ViewBuilder private var emptyHint: some View {
        if items.isEmpty && !model.shelfQuery.isEmpty {
            Text("没有找到“\(model.shelfQuery)”").font(.system(size: 13)).foregroundStyle(p.text3)
        }
    }

    private var emptyShelf: some View {
        VStack(spacing: 14) {
            NewBookDropCard(minHeight: 280).frame(maxWidth: 560)
            ReleaseSampleButtons()
            Text("书架还是空的。导入一本 EPUB、MOBI、PDF、TXT 或 Markdown，开始做第一本有声书。")
                .font(.system(size: 12.5)).foregroundStyle(p.text3)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .padding(24)
    }
}

/// 顶部“继续制作”横幅：最近打开的项目、上次章名、完成度。
private struct ContinueBanner: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let item: RecentProject

    var body: some View {
        HStack(spacing: 14) {
            BookCover(title: item.title).frame(width: 36, height: 48)
            VStack(alignment: .leading, spacing: 4) {
                Text([item.title, item.lastChapterTitle].compactMap { $0 }.joined(separator: " / "))
                    .font(.system(size: 14, weight: .semibold)).lineLimit(1)
                Text("已渲染 \(Format.percent(item.progress)) · \(item.chaptersLabel) · 上次打开 \(Format.relative(item.lastOpened))")
                    .font(.system(size: 12).monospacedDigit()).foregroundStyle(p.text3)
            }
            Spacer(minLength: 16)
            ProgressBar(value: item.progress, tint: item.progress >= 1 ? p.green : p.amber, height: 4).frame(width: 140)
            Button { model.openFromShelf(item) } label: {
                HStack(spacing: 6) { Text("继续制作"); Image(systemName: "arrow.right") }
            }
            .buttonStyle(PrimaryButtonStyle()).disabled(model.isOpening)
            .help("回到《\(item.title)》")
        }
        .awCard(radius: 12, padding: 12)
    }
}
