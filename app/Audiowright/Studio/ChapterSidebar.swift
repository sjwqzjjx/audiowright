// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 第二栏：书信息与标签、章节（卷章树 / 平铺）、全书完成度。
struct ChapterSidebar: View {
    @Environment(\.palette) private var p
    let store: ProjectStore

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            projectHeader.padding(.horizontal, 14).padding(.top, 6).padding(.bottom, 6)
            ChapterTree(store: store)
            bookProgress.padding(.horizontal, 14).padding(.vertical, 12)
        }
    }

    private var projectHeader: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 10) {
                BookCover(title: store.summary.title).frame(width: 30, height: 40)
                VStack(alignment: .leading, spacing: 2) {
                    Text(store.summary.title).font(.system(size: 14, weight: .bold)).lineLimit(1)
                    Text(store.summary.author ?? "佚名").font(.system(size: 11.5)).foregroundStyle(p.text3).lineLimit(1)
                }
            }
            HStack(spacing: 6) {
                if store.summary.volumeCount > 0 { tag("\(store.summary.volumeCount) 卷") }
                tag("\(store.summary.chapterCount) 章")
                tag(Format.wan(store.summary.charCount))
            }
        }
    }

    private func tag(_ text: String) -> some View {
        Text(text).font(.system(size: 11, weight: .medium)).foregroundStyle(p.text2)
            .padding(.horizontal, 7).padding(.vertical, 3)
            .background(Capsule().fill(p.hover))
    }

    private var bookProgress: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("全书完成度").font(.system(size: 12)).foregroundStyle(p.text2)
                Spacer()
                Text(Format.percent(store.bookFraction)).font(.system(size: 12, weight: .semibold).monospacedDigit())
            }
            ProgressBar(value: store.bookFraction)
        }
    }
}

/// 章节列表：按卷章显示两层树（默认展开当前卷），直接按章平铺（卷名小字在上、连续编号）。
/// 顶部“跳到卷 / 章”搜索；章右键“渲染本章”，卷右键“渲染整卷”。
struct ChapterTree: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let store: ProjectStore
    @State private var query = ""
    @State private var expanded: Set<Int64> = []

    private var showTree: Bool { store.structure == .volumes && !store.volumes.isEmpty }
    private var volumeTitles: [Int64: String] { Dictionary(uniqueKeysWithValues: store.volumes.map { ($0.id, $0.title) }) }

    /// 正文章的连续编号（平铺时显示）。
    private var numbers: [Int64: Int] {
        var n = 0
        var out: [Int64: Int] = [:]
        for c in store.chapters where c.kind == .body {
            n += 1
            out[c.id] = n
        }
        return out
    }

    var body: some View {
        VStack(spacing: 0) {
            header.padding(.horizontal, 14).padding(.top, 8).padding(.bottom, 8)
            if store.chapters.count > 12 || !store.volumes.isEmpty {
                searchField.padding(.horizontal, 12).padding(.bottom, 8)
            }
            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(spacing: 2) { rows }.padding(.horizontal, 8)
                        .id(showTree)  // 换结构时整列重建，避免沿用旧行
                }
                .onAppear {
                    if let id = store.selectedChapterID {
                        if let v = store.selectedChapter?.volumeId { expanded.insert(v) }
                        proxy.scrollTo(id, anchor: .center)
                    }
                }
            }
        }
    }

    private var header: some View {
        HStack(spacing: 8) {
            Text("章节").font(.system(size: 11.5, weight: .medium)).foregroundStyle(p.text3)
            Spacer()
            if !store.volumes.isEmpty {
                Menu {
                    Button("按卷章") { Task { await store.setStructure(.volumes) } }
                    Button("直接按章") { Task { await store.setStructure(.flat) } }
                } label: {
                    Text(store.structure == .volumes ? "按卷章" : "直接按章").font(.system(size: 11.5)).foregroundStyle(p.text2)
                }
                .menuStyle(.button).buttonStyle(.plain).fixedSize()
                .help("书的结构：按卷章显示成树，直接按章平铺连续编号")
            } else {
                Text("\(store.chapters.count)").font(.system(size: 12)).foregroundStyle(p.text3)
            }
        }
    }

    @ViewBuilder private var rows: some View {
        let q = query.trimmingCharacters(in: .whitespaces)
        // 每次刷新只算一遍；放进行里算的话，上千章的书每一行都要重扫全书
        let numbers = numbers
        let volumeTitles = volumeTitles
        if !q.isEmpty {
            let hits = store.chapters.filter { c in
                c.title.localizedCaseInsensitiveContains(q) || (c.volumeId.flatMap { volumeTitles[$0] } ?? "").contains(q)
            }
            ForEach(hits.prefix(200), id: \.id) { chapterRow($0, flat: true, numbers, volumeTitles) }
            if hits.isEmpty {
                Text("没有找到“\(q)”").font(.system(size: 12)).foregroundStyle(p.text3).padding(.top, 20)
            }
        } else if showTree {
            ForEach(store.chapters(in: nil), id: \.id) { chapterRow($0, flat: false, numbers, volumeTitles) }
            ForEach(store.volumes, id: \.id) { v in
                ChapterVolumeRow(store: store, volume: v, expanded: expanded.contains(v.id)) {
                    expanded = expanded.symmetricDifference([v.id])
                }
                if expanded.contains(v.id) {
                    ForEach(store.chapters(in: v.id), id: \.id) { chapterRow($0, flat: false, numbers, volumeTitles).padding(.leading, 14) }
                }
            }
        } else {
            ForEach(store.chapters, id: \.id) { chapterRow($0, flat: true, numbers, volumeTitles) }
        }
    }

    private func chapterRow(_ c: ChapterInfo, flat: Bool, _ numbers: [Int64: Int],
                            _ volumeTitles: [Int64: String]) -> some View {
        let number = numbers[c.id].map { String(format: store.chapters.count > 99 ? "%03d" : "%02d", $0) }
        return ChapterRowView(
            chapter: c, number: flat || !showTree ? number : nil,
            prefix: flat ? c.volumeId.flatMap { volumeTitles[$0] } : nil,
            status: store.chapterStatus[c.id], selected: c.id == store.selectedChapterID
        ) {
            Task { await model.selectChapter(c.id) }
        } render: {
            Task { await model.renderer?.enqueueChapter(c.id) }
        }
    }

    private var searchField: some View {
        HStack(spacing: 6) {
            Image(systemName: "arrow.turn.down.right").font(.system(size: 11)).foregroundStyle(p.text3)
            TextField("跳到卷 / 章", text: $query).textFieldStyle(.plain).font(.system(size: 12))
            if !query.isEmpty {
                Button { query = "" } label: { Image(systemName: "xmark.circle.fill").foregroundStyle(p.text3) }
                    .buttonStyle(.plain).help("清空")
            }
        }
        .padding(.horizontal, 9).frame(height: 28)
        .background(RoundedRectangle(cornerRadius: 8).fill(p.field.opacity(0.6)))
        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(p.line))
    }
}
