// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 卷行：折叠箭头、卷名、章数、完成度。右键“渲染整卷”。
struct ChapterVolumeRow: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let store: ProjectStore
    let volume: VolumeInfo
    let expanded: Bool
    let toggle: () -> Void
    @State private var hovering = false

    var body: some View {
        let s = store.volumeStatus(volume.id)
        let progress = s.total == 0 ? 0 : Double(s.ready) / Double(s.total)
        Button(action: toggle) {
            VStack(alignment: .leading, spacing: 5) {
                HStack(spacing: 6) {
                    Image(systemName: "chevron.right").font(.system(size: 9, weight: .bold)).foregroundStyle(p.text3)
                        .rotationEffect(.degrees(expanded ? 90 : 0))
                    Text(volume.title).font(.system(size: 13, weight: .semibold)).lineLimit(1)
                    Spacer(minLength: 4)
                    Text("\(volume.chapterCount) 章").font(.system(size: 11)).foregroundStyle(p.text3)
                    if progress >= 1 {
                        AWIcon("status-done", size: 13).foregroundStyle(p.green)
                    } else if progress > 0 {
                        Text(Format.percent(progress)).font(.system(size: 11, weight: .semibold).monospacedDigit())
                            .foregroundStyle(p.amber)
                    }
                    if s.failed > 0 {
                        Text("\(s.failed)").font(.system(size: 10, weight: .bold)).foregroundStyle(p.red)
                    }
                }
                ProgressBar(value: progress, tint: progress >= 1 ? p.green : p.amber, height: 2.5).padding(.leading, 15)
            }
            .padding(.horizontal, 10).padding(.vertical, 8)
            .background(RoundedRectangle(cornerRadius: Metrics.rowRadius).fill(hovering ? p.hover : .clear))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .help("\(volume.title) · \(volume.chapterCount) 章")
        .contextMenu {
            Button("渲染整卷") { Task { await model.renderer?.enqueueVolume(volume.id) } }
                .disabled(model.renderer == nil)
        }
    }
}

/// 章行：编号（平铺时）、卷名小字、章名、状态。右键“渲染本章”。
struct ChapterRowView: View {
    @Environment(\.palette) private var p
    let chapter: ChapterInfo
    let number: String?
    let prefix: String?
    let status: RenderStatus?
    let selected: Bool
    let action: () -> Void
    let render: () -> Void
    @State private var hovering = false

    var body: some View {
        Button(action: action) {
            HStack(spacing: 8) {
                if let number {
                    Text(number).font(.system(size: 11, weight: .medium).monospacedDigit())
                        .foregroundStyle(selected ? p.selText : p.text3)
                }
                VStack(alignment: .leading, spacing: 1) {
                    if let prefix {
                        Text("\(prefix) ·").font(.system(size: 10.5)).foregroundStyle(p.text3).lineLimit(1)
                    }
                    Text(chapter.title).font(.system(size: 13, weight: selected ? .semibold : .regular)).lineLimit(1)
                }
                Spacer(minLength: 4)
                if chapter.narrate {
                    ChapterStatusView(status: status)
                } else {
                    Text("不朗读").font(.system(size: 10.5)).foregroundStyle(p.text3)
                }
            }
            .opacity(chapter.narrate ? 1 : 0.6)
            .padding(.horizontal, 10).frame(height: prefix == nil ? 32 : 40)
            .background(RoundedRectangle(cornerRadius: Metrics.rowRadius)
                .fill(selected ? p.selFill : (hovering ? p.hover : .clear)))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovering = $0 }
        .help(prefix.map { "\($0) · \(chapter.title)" } ?? chapter.title)
        .contextMenu {
            Button("渲染本章", action: render).disabled(!chapter.narrate)
        }
    }
}
