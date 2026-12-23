// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

struct MixTracks: View {
    @Bindable var session: MixSession
    let model: AppModel
    var replace: (MixClip) -> Void

    var body: some View {
        VStack(spacing: 12) {
            transport
            if let clock = session.timeline, clock.durationMs > 0 {
                MixRuler(timeline: clock, clips: session.clips, positions: session.positions, player: model.player,
                         selected: $session.selected, chapter: session.chapter)
            }
            if let error = model.player?.error { Text(error).foregroundStyle(.orange) }
            if session.clips.isEmpty {
                ContentUnavailableView("本章还没有音轨", systemImage: "waveform",
                                       description: Text("在「素材与建议」选择起始句，试听并添加配乐、环境声或音效。"))
            } else {
                HSplitView {
                    List(session.clips, id: \.id, selection: $session.selected) { clip in
                        VStack(alignment: .leading, spacing: 5) {
                            Label(clip.settings.name, systemImage: clip.settings.muted ? "speaker.slash" : "waveform")
                                .lineLimit(1)
                            let state = trackState(clip)
                            Text(state ?? "\(MixRuler.title(clip.settings.kind)) · \(String(format: "%.1f", clip.settings.gainDb)) dB")
                                .font(.caption).foregroundStyle(state == nil ? .secondary : Color.orange)
                        }
                        .padding(.vertical, 4)
                    }.frame(minWidth: 165, idealWidth: 220)
                    if let clip = session.clips.first(where: { $0.id == session.selected }) {
                        MixInspector(clip: clip, session: session, replace: replace)
                            .id(clip).frame(minWidth: 530)
                    } else {
                        Text("选择一条音轨调整").frame(maxWidth: .infinity)
                    }
                }
            }
        }
    }

    private func trackState(_ clip: MixClip) -> String? {
        if clip.first == nil || (clip.settings.rangeMode == "range" && clip.last == nil) { return "原句已删除 · 待定位" }
        switch session.issue(for: clip.id)?.kind {
        case .missingSound: return "素材缺失 · 已静音"
        case .noPlace: return "无处可放 · 不会出现在成品里"
        case nil: return session.drafts[clip.id] == nil ? nil : "有修改未应用"
        }
    }

    /// 播放键只管窗口固定的这一章。
    private func togglePlayback() async {
        guard let player = model.player else { return }
        if player.isActive, player.chapterID == session.chapter { return player.toggle() }
        if session.store.selectedChapterID == session.chapter, let line = session.store.selectedSegmentID {
            await player.play(segment: line, chapter: session.chapter)
        } else {
            await player.play(chapter: session.chapter)
        }
    }

    private var transport: some View {
        HStack(spacing: 12) {
            Button(model.player?.state == .playing ? "暂停" : "播放", systemImage: model.player?.state == .playing ? "pause.fill" : "play.fill") {
                Task { await togglePlayback() }
            }.disabled(model.player == nil)
            Button("从音轨起点听") {
                guard let clip = session.clips.first(where: { $0.id == session.selected }),
                      let first = clip.first else { return }
                Task {
                    if let line = session.timeline?.entries.first(where: { $0.segmentId == first }) {
                        let ms = max(0, Int64(line.startMs) + Int64(clip.settings.offsetMs) - 350)
                        await model.player?.play(chapter: session.chapter, fromMs: UInt64(ms))
                    } else { await model.player?.play(segment: first, chapter: session.chapter) }
                }
            }.disabled(session.selected == nil || model.player == nil)
            if let t = session.timeline {
                let pos = model.player?.chapterID == session.chapter ? model.player?.positionMs ?? 0 : 0
                Text("\(Double(pos)/1000, specifier: "%.1f") / \(Double(t.durationMs)/1000, specifier: "%.1f") 秒")
                    .monospacedDigit().font(.caption)
                if !t.complete { Text("仅显示已生成部分").font(.caption).foregroundStyle(.secondary) }
            }
            Spacer()
            Button("撤销", systemImage: "arrow.uturn.backward") { Task { await session.replay(redo: false) } }
                .disabled(!session.canReplay(redo: false) || session.busy)
            Button("重做", systemImage: "arrow.uturn.forward") { Task { await session.replay(redo: true) } }
                .disabled(!session.canReplay(redo: true) || session.busy)
            Button("刷新", systemImage: "arrow.clockwise") { Task { await session.reload() } }
                .labelStyle(.iconOnly).disabled(session.busy)
        }
    }
}

/// 人声与三种素材共用一条章时钟。点击空白处定位，点击素材选择对应事件。
private struct MixRuler: View {
    let timeline: ChapterTimeline
    let clips: [MixClip]
    let positions: [Int64: MixPosition]
    let player: ChapterPlayer?
    @Binding var selected: Int64?
    let chapter: Int64
    private let kinds = ["voice", "music", "ambience", "sfx"]

    static func title(_ kind: String) -> String {
        switch kind {
        case "voice": "人声"
        case "music": "配乐"
        case "ambience": "环境"
        default: "音效"
        }
    }

    var body: some View {
        let duration = Double(max(timeline.durationMs, 1))
        HStack(spacing: 10) {
            VStack(spacing: 0) {
                ForEach(kinds, id: \.self) { Text(Self.title($0)).font(.caption).frame(height: 23) }
            }
            GeometryReader { proxy in
                let scale = proxy.size.width / duration
                ZStack(alignment: .topLeading) {
                    Canvas { context, size in
                        for row in 0..<4 {
                            context.fill(Path(CGRect(x: 0, y: row * 23 + 1, width: Int(size.width), height: 21)),
                                         with: .color(.secondary.opacity(0.08)))
                        }
                        for entry in timeline.entries {
                            let rect = CGRect(x: Double(entry.startMs)*scale, y: 3,
                                              width: max(1, Double(entry.endMs - entry.startMs)*scale-1), height: 17)
                            context.fill(Path(roundedRect: rect, cornerRadius: 2), with: .color(.secondary.opacity(0.5)))
                        }
                    }
                    .contentShape(Rectangle())
                    .onTapGesture { point in
                        let ms = UInt64(min(duration, max(0, point.x / scale)))
                        Task { await player?.play(chapter: chapter, fromMs: ms) }
                    }
                    ForEach(clips, id: \.id) { clip in
                        if let position = positions[clip.id] {
                            let s = clip.settings
                            let x = Double(position.startFrame)/48
                            let end = Double(position.endFrame)/48
                            let row = kinds.firstIndex(of: s.kind) ?? 3
                            if end > max(0, x) && x < duration {
                                let color: Color = row == 1 ? .indigo : (row == 2 ? .teal : .orange)
                                RoundedRectangle(cornerRadius: 3)
                                    .fill(color.opacity(s.muted ? 0.18 : 0.80))
                                    .overlay { if selected == clip.id { RoundedRectangle(cornerRadius: 3).stroke(.primary, lineWidth: 1.5) } }
                                    .frame(width: max(4, (min(end,duration)-max(0,x))*scale), height: 16)
                                    .offset(x: max(0,x)*scale, y: CGFloat(row*23+3))
                                    .help(s.name).onTapGesture { selected = clip.id }
                            }
                        }
                    }
                    if let player, player.chapterID == chapter {
                        Rectangle().fill(.primary).frame(width: 1.5).offset(x: Double(player.positionMs)*scale)
                            .allowsHitTesting(false)
                    }
                }.clipped()
            }
        }.frame(height: 92)
    }
}
