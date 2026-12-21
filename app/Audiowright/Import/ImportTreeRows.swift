// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 预览树摊平成行：按卷章时卷行 + 展开的章；直接按章时去掉卷行、正文章连续编号、章名前带卷名。
struct ImportTreeEntry: Identifiable {
    let node: PreviewNode
    var children: [PreviewNode] = []
    var number: Int?
    var prefix: String?
    var indented = false
    var id: UInt32 { node.id }
}

enum ImportTreeEntries {
    static func make(nodes: [PreviewNode], volumes: Bool, expanded: Set<UInt32>) -> [ImportTreeEntry] {
        let titles = Dictionary(nodes.filter { $0.kind == .volume }.map { ($0.id, $0.title) }, uniquingKeysWith: { a, _ in a })
        var out: [ImportTreeEntry] = []
        var n = 0
        for node in nodes {
            if node.kind == .volume {
                guard volumes else { continue }
                out.append(ImportTreeEntry(node: node, children: nodes.filter { $0.parent == node.id }))
                continue
            }
            let inVolume = node.parent != nil && titles[node.parent!] != nil
            if node.chapterKind == .body { n += 1 }
            if volumes && inVolume {
                guard expanded.contains(node.parent!) else { continue }
                out.append(ImportTreeEntry(node: node, indented: true))
            } else {
                let prefix = volumes ? nil : node.parent.flatMap { titles[$0] }
                out.append(ImportTreeEntry(node: node, number: node.chapterKind == .body ? n : nil, prefix: prefix))
            }
        }
        return out
    }
}

/// 卷行：勾选 = 整卷朗读；汇总章数、字数、时长；点箭头展开。
struct ImportVolumeRow: View {
    @Environment(\.palette) private var p
    let store: ImportStore
    let node: PreviewNode
    let children: [PreviewNode]
    let expanded: Bool
    let toggle: () -> Void

    var body: some View {
        let on = store.selectedNodeID == node.id
        let allOn = !children.isEmpty && children.allSatisfy(\.narrate)
        let chars = children.reduce(UInt64(0)) { $0 + UInt64($1.charCount) }
        let ms = children.reduce(UInt64(0)) { $0 + $1.estDurationMs }
        HStack(spacing: 0) {
            Toggle("", isOn: Binding(get: { allOn }, set: { v in Task { await store.setNarrate(children.map(\.id), v) } }))
                .toggleStyle(.checkbox).labelsHidden().frame(width: 46)
            Button(action: toggle) {
                Image(systemName: "chevron.right").font(.system(size: 10, weight: .bold)).foregroundStyle(p.text2)
                    .rotationEffect(.degrees(expanded ? 90 : 0)).frame(width: 20, height: 24)
            }
            .buttonStyle(.plain).help(expanded ? "收起本卷" : "展开本卷")
            Text(node.title).font(.system(size: 13.5, weight: .semibold)).lineLimit(1)
            Text("\(children.count) 章").font(.system(size: 11.5)).foregroundStyle(p.text3).padding(.leading, 8)
            Spacer()
            Text(Format.wan(chars)).font(.system(size: 12).monospacedDigit()).foregroundStyle(p.text2)
                .frame(width: 90, alignment: .trailing)
            Text(Format.duration(ms: ms)).font(.system(size: 12)).foregroundStyle(p.text2)
                .frame(width: 90, alignment: .trailing).padding(.trailing, 14)
        }
        .frame(height: 38)
        .background(on ? p.selFill : p.hover.opacity(0.6))
        .contentShape(Rectangle())
        .onTapGesture { store.selectedNodeID = on ? nil : node.id }
    }
}

/// 章行：朗读勾选、编号、章名、前置 / 后置标记、字数、预计时长。
struct ImportChapterRow: View {
    @Environment(\.palette) private var p
    let store: ImportStore
    let node: PreviewNode
    let number: Int?
    let prefix: String?
    let indent: CGFloat
    let numberWidth: Int

    var body: some View {
        let on = store.selectedNodeID == node.id
        HStack(spacing: 0) {
            Toggle("", isOn: Binding(get: { node.narrate }, set: { v in Task { await store.setNarrate([node.id], v) } }))
                .toggleStyle(.checkbox).labelsHidden().frame(width: 46)
            HStack(spacing: 8) {
                if let number {
                    Text(String(format: "%0\(numberWidth)d", number)).font(.system(size: 11.5).monospacedDigit())
                        .foregroundStyle(p.text3)
                }
                Text(prefix.map { "\($0) · \(node.title)" } ?? node.title)
                    .font(.system(size: 13, weight: .medium)).lineLimit(1)
                if node.chapterKind != .body {
                    Text("\(node.chapterKind == .front ? "前置内容" : "后置内容") · 默认不朗读")
                        .font(.system(size: 10.5, weight: .medium)).foregroundStyle(p.amber)
                        .padding(.horizontal, 6).frame(height: 18).background(Capsule().fill(p.amber.opacity(0.12)))
                } else if node.maybeFront {
                    Text("可能是前置页")
                        .font(.system(size: 10.5, weight: .medium)).foregroundStyle(p.text2)
                        .padding(.horizontal, 6).frame(height: 18).background(Capsule().fill(p.text3.opacity(0.12)))
                        .help("看起来像版权页、目录或书名页，但不确定；需要跳过就取消勾选")
                }
            }
            .padding(.leading, indent)
            Spacer(minLength: 8)
            Text(Int(node.charCount).formatted()).font(.system(size: 12).monospacedDigit()).foregroundStyle(p.text2)
                .frame(width: 90, alignment: .trailing)
            Text(Format.duration(ms: node.estDurationMs)).font(.system(size: 12)).foregroundStyle(p.text3)
                .frame(width: 90, alignment: .trailing).padding(.trailing, 14)
        }
        .frame(height: 34)
        .opacity(node.narrate ? 1 : 0.6)
        .background(on ? p.selFill : .clear)
        .contentShape(Rectangle())
        .onTapGesture { store.selectedNodeID = on ? nil : node.id }
    }
}
