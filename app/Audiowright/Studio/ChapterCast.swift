// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 只列当前章说过话的角色，切章时跟着换。
struct ChapterCastSection: View {
    @Environment(\.palette) private var p
    let store: ProjectStore
    let casting: CastingStore

    private struct Key: Equatable {
        let chapter: Int64?
        let revision: Int
    }

    var body: some View {
        let roles = casting.chapterRoles
        CollapsibleSection(title: "本章角色", trailing: "\(roles.count)") {
            if roles.isEmpty {
                Text(empty).font(.system(size: 12)).foregroundStyle(p.text3).fixedSize(horizontal: false, vertical: true)
            } else {
                LazyVStack(alignment: .leading, spacing: 10) {
                    ForEach(roles) { CastEntryRow(store: store, casting: casting, entry: $0.entry, inChapter: $0.lines) }
                }
            }
        }
        .task(id: Key(chapter: store.selectedChapterID, revision: store.castRevision)) { await store.countChapterSpeakers() }
    }

    private var empty: String {
        switch casting.phase {
        case .idle: "这一章还没有识别出说话的角色。"
        case .review: "这一章没有角色说话。"
        case .running, .paused: "选角完成后，这里列出这一章的角色。"
        }
    }
}

/// 全书角色：可搜索、筛选，滚到底再接着列。
struct CastLibrarySection: View {
    @Environment(\.palette) private var p
    let store: ProjectStore
    let casting: CastingStore
    @State private var text = ""
    @State private var filter = CastFilter.all
    @State private var limit = Self.page
    static let page = 40

    var body: some View {
        let library = casting.library
        CollapsibleSection(title: "本书角色库", trailing: "\(library.entries.count)") {
            if library.entries.isEmpty {
                Text("还没有角色。选角之后这里列出识别出的角色和他们的声音。").font(.system(size: 12)).foregroundStyle(p.text3)
                    .fixedSize(horizontal: false, vertical: true)
            } else {
                let found = library.matching(filter, text)
                LazyVStack(alignment: .leading, spacing: 10) {
                    if library.entries.count > Self.page || filter != .all || !text.isEmpty { controls(found.count) }
                    ForEach(found.prefix(limit)) { CastEntryRow(store: store, casting: casting, entry: $0) }
                    if found.count > limit {
                        // 露出来时接着列下一页；id 随页数变，还在屏幕里时能再次触发
                        Text("还有 \(found.count - limit) 个…").font(.system(size: 11.5)).foregroundStyle(p.text3)
                            .frame(maxWidth: .infinity, minHeight: 24)
                            .id("more-\(limit)")
                            .onAppear { limit += Self.page }
                    }
                }
            }
        }
        .onChange(of: store.castRevision, initial: true) { casting.rebuildLibrary() }
        .onChange(of: filter) { limit = Self.page }
        .onChange(of: text) { limit = Self.page }
    }

    private func controls(_ count: Int) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            TextField("搜索名字或别名", text: $text).textFieldStyle(.plain).fieldBox()
            Picker("", selection: $filter) {
                ForEach(CastFilter.allCases, id: \.self) { Text($0.title).tag($0).help($0.help) }
            }
            .pickerStyle(.segmented).labelsHidden().controlSize(.small)
            Text(count == 0 ? "没有符合的角色" : "\(count) 个 · \(filter.help)").font(.system(size: 11)).foregroundStyle(p.text3)
        }
    }
}
