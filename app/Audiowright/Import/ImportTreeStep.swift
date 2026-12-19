// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 第 ② 步：确认分章。有卷时可选“按卷章 / 直接按章”，卷行汇总章数、字数、时长；
/// 前置 / 后置内容默认不朗读；选中一行后可合并、拆分、改卷 / 章、重命名。
struct ImportTreeStep: View {
    @Environment(\.palette) private var p
    let store: ImportStore
    @State private var expanded: Set<UInt32> = []
    @State private var splitting = false
    @State private var renaming = false

    private var preview: ImportPreview? { store.preview }
    private var nodes: [PreviewNode] { preview?.nodes ?? [] }
    private var showVolumes: Bool { store.structure == .volumes && (preview?.hasVolumes ?? false) }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            header
            if preview?.hasVolumes == true {
                HStack(spacing: 10) {
                    Text("结构").font(.system(size: 12.5, weight: .medium))
                    Picker("", selection: Binding(get: { store.structure }, set: { store.structure = $0 })) {
                        Text("按卷章").tag(ProjectStructure.volumes)
                        Text("直接按章（不分卷，章节连续编号）").tag(ProjectStructure.flat)
                    }
                    .pickerStyle(.radioGroup).horizontalRadioGroupLayout().labelsHidden()
                    Spacer()
                }
                .font(.system(size: 12.5))
            }
            table
            actions
            notices
        }
        .onAppear {
            if expanded.isEmpty, let first = nodes.first(where: { $0.kind == .volume }) { expanded = [first.id] }
        }
    }

    private var header: some View {
        HStack(spacing: 10) {
            AWIcon("chapters", size: 18).foregroundStyle(p.glyph)
            VStack(alignment: .leading, spacing: 2) {
                Text(store.fileURL?.lastPathComponent ?? "").font(.system(size: 14, weight: .semibold))
                Text(summaryLine).font(.system(size: 11.5)).foregroundStyle(p.text2)
            }
            Spacer()
        }
    }

    private var summaryLine: String {
        guard let preview else { return "" }
        let base = preview.hasVolumes ? "识别到 \(preview.volumeCount) 卷 · \(preview.chapterCount) 章" : "识别到 \(preview.chapterCount) 章"
        return "\(base) · \(Format.wan(preview.totalChars)) · 《\(preview.title)》\(preview.author.map { " \($0)" } ?? "")"
    }

    private var table: some View {
        VStack(spacing: 0) {
            HStack(spacing: 0) {
                Text("朗读").frame(width: 46)
                Text(showVolumes ? "卷 / 章" : "章节")
                Spacer()
                Text("字数").frame(width: 90, alignment: .trailing)
                Text("预计时长").frame(width: 90, alignment: .trailing).padding(.trailing, 14)
            }
            .font(.system(size: 11, weight: .medium)).foregroundStyle(p.text3).frame(height: 30)
            Hairline()
            ScrollView { LazyVStack(spacing: 0) { rows } }
        }
        .awCard(padding: 0)
    }

    @ViewBuilder private var rows: some View {
        let entries = ImportTreeEntries.make(nodes: nodes, volumes: showVolumes, expanded: expanded)
        ForEach(entries) { entry in
            if entry.node.kind == .volume {
                ImportVolumeRow(store: store, node: entry.node, children: entry.children,
                                expanded: expanded.contains(entry.node.id)) {
                    expanded = expanded.symmetricDifference([entry.node.id])
                }
            } else {
                ImportChapterRow(store: store, node: entry.node, number: entry.number,
                                 prefix: entry.prefix, indent: entry.indented ? 22 : 0,
                                 numberWidth: nodes.count > 99 ? 3 : 2)
            }
        }
    }

    private var actions: some View {
        let node = store.selectedNode
        let isChapter = node?.kind == .chapter
        return HStack(spacing: 8) {
            Button { if let node { Task { await store.merge(node.id) } } } label: {
                Label("合并到上一章", systemImage: "arrow.up.to.line")
            }
            .buttonStyle(GhostButtonStyle()).disabled(!isChapter)
            Button { splitting = true } label: { Label("从这里拆分…", systemImage: "scissors") }
                .buttonStyle(GhostButtonStyle()).disabled(!isChapter || (node?.paragraphCount ?? 0) < 2)
                .popover(isPresented: $splitting, arrowEdge: .top) {
                    if let node { ImportSplitPicker(store: store, node: node) { splitting = false } }
                }
            Button { if let node { Task { await store.toggleKind(node.id) } } } label: {
                Label(node?.kind == .volume ? "设为章" : "设为卷", systemImage: "list.bullet.indent")
            }
            .buttonStyle(GhostButtonStyle()).disabled(node == nil || (node?.chapterKind ?? .body) != .body)
            Button { renaming = true } label: { Label("重命名…", systemImage: "pencil") }
                .buttonStyle(GhostButtonStyle()).disabled(node == nil)
                .popover(isPresented: $renaming, arrowEdge: .top) {
                    if let node { ImportRenameField(store: store, node: node) { renaming = false } }
                }
            Text(node.map { "已选：\($0.title)" } ?? "先点选一行，再合并、拆分或改层级")
                .font(.system(size: 11.5)).foregroundStyle(p.text3).lineLimit(1)
            Spacer()
        }
    }

    @ViewBuilder private var notices: some View {
        let lines = (store.editError.map { [$0] } ?? []) + (preview?.warnings ?? [])
        if !lines.isEmpty {
            VStack(alignment: .leading, spacing: 4) {
                ForEach(Array(lines.prefix(3).enumerated()), id: \.offset) { i, line in
                    HStack(spacing: 6) {
                        AWIcon("status-needs-review", size: 12)
                        Text(line).lineLimit(1)
                    }
                    .foregroundStyle(i == 0 && store.editError != nil ? p.red : p.amber)
                }
            }
            .font(.system(size: 11.5))
        }
    }
}
