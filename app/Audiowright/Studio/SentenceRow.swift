// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

extension SegmentKind {
    var label: String {
        switch self {
        case .narration: "旁白"
        case .dialogue: "对白"
        case .heading: "标题"
        case .pause: "停顿"
        }
    }

    var roleIndex: Int? {
        switch self {
        case .narration: 0
        case .dialogue: 1
        case .heading: 2
        case .pause: nil
        }
    }
}

/// 句子行：行号、类型色条、文字（两行截断）、失败原因与“重试”、状态、展开按钮。单击选中，双击行内编辑。
struct SentenceRow: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let store: ProjectStore
    let segment: SegmentInfo
    @State private var hovering = false

    private var isSelected: Bool { store.selectedSegmentID == segment.id }
    private var isEditing: Bool { store.editingSegmentID == segment.id }
    private var isExpanded: Bool { store.expandedSegmentID == segment.id }
    /// 正在朗读这一句（跟读高亮）。
    private var isPlaying: Bool {
        guard let player = model.player, player.isActive, player.chapterID == segment.chapterId else { return false }
        return player.currentSegmentID == segment.id
    }
    private var editable: Bool { segment.kind != .pause }
    private var tint: Color { segment.kind.roleIndex.map { p.role($0) } ?? p.text3 }

    var body: some View {
        HStack(spacing: 0) {
            Text("\(segment.idx + 1)").font(.system(size: 12, weight: .medium).monospacedDigit())
                .foregroundStyle(p.text3).frame(width: 56, alignment: .trailing)
            Group {
                if let name = model.casting?.previewSpeaker(segment).map(ReviewNames.plain) {
                    Label(name, systemImage: "person.badge.clock")
                        .font(.system(size: 12, weight: .medium)).foregroundStyle(p.accent)
                        .lineLimit(1).help("待审核 · \(name)")
                } else if store.narrationMode == .multi, segment.kind == .dialogue {
                    SpeakerCapsule(store: store, segment: segment)
                } else {
                    HStack(spacing: 8) {
                        RoundedRectangle(cornerRadius: 1.5).fill(tint).frame(width: 3, height: 18)
                        Text(segment.kind.label).font(.system(size: 13, weight: .medium)).foregroundStyle(tint)
                    }
                }
            }
            .frame(width: 84, alignment: .leading).padding(.leading, 18)
            content
            Spacer(minLength: 12)
            trailing.frame(minWidth: 96, alignment: .trailing)
        }
        .padding(.horizontal, 12).frame(minHeight: 40)
        .background(background)
        .contentShape(Rectangle())
        .onTapGesture(count: 2) { if editable { store.editingSegmentID = segment.id } }
        .onTapGesture { store.selectedSegmentID = segment.id }
        .onHover { hovering = $0 }
        .contextMenu {
            Button("从这里播放") { Task { await model.play(from: segment.id) } }.disabled(model.player == nil)
            Button("编辑句子") { store.editingSegmentID = segment.id }.disabled(!editable)
            Button("重新合成") { regenerate() }.disabled(model.renderer == nil)
            Button(isExpanded ? "收起" : "展开朗读设置") { toggleDrawer() }.disabled(!editable)
        }
    }

    @ViewBuilder private var content: some View {
        if isEditing {
            InlineEditor(initial: segment.textRaw) { text in
                Task {
                    if text != segment.textRaw, await store.updateText(segment.id, text) {
                        model.afterEdit()
                    } else {
                        store.editingSegmentID = nil
                    }
                }
            } onCancel: {
                store.editingSegmentID = nil
            }
        } else {
            VStack(alignment: .leading, spacing: 3) {
                Text(segment.kind == .pause ? "停顿 \(String(format: "%.1f", Double(segment.pauseMs ?? 0) / 1000)) 秒" : segment.textRaw)
                    .font(.system(size: 14)).foregroundStyle(segment.kind == .pause ? p.text3 : p.text).lineLimit(2)
                if segment.spokenOverride {
                    Text("朗读：\(segment.textSpoken)").font(.system(size: 11.5)).foregroundStyle(p.text3).lineLimit(1)
                }
                if segment.status == .failed {
                    Text(CoreErrorText.failureReason(store.failureReasons[segment.id]))
                        .font(.system(size: 11.5)).foregroundStyle(p.red).lineLimit(2)
                }
            }
            .padding(.vertical, 6)
        }
    }

    private var trailing: some View {
        HStack(spacing: 10) {
            if segment.status == .failed {
                Button("重试", action: regenerate)
                    .buttonStyle(.plain)
                    .font(.system(size: 12, weight: .semibold)).foregroundStyle(p.red)
                    .padding(.horizontal, 8).padding(.vertical, 3)
                    .background(Capsule().fill(p.red.opacity(0.12)))
                    .disabled(model.renderer == nil)
            }
            Button { Task { await model.play(from: segment.id) } } label: {
                Image(systemName: isPlaying ? "speaker.wave.2.fill" : "play.fill").font(.system(size: 10, weight: .bold))
                    .foregroundStyle(isPlaying ? p.accent : p.text2)
                    .frame(width: 24, height: 24)
                    .background(RoundedRectangle(cornerRadius: 6).fill(p.hover))
            }
            .buttonStyle(.plain)
            .opacity(hovering || isPlaying ? 1 : 0)
            .disabled(model.player == nil)
            .help("从这里播放")
            SegmentStatusIcon(status: segment.status)
            Button(action: toggleDrawer) {
                Image(systemName: "chevron.down").font(.system(size: 10, weight: .bold))
                    .rotationEffect(.degrees(isExpanded ? 180 : 0))
                    .foregroundStyle(isExpanded ? p.selText : p.text2)
                    .frame(width: 24, height: 24)
                    .background(RoundedRectangle(cornerRadius: 6).fill(isExpanded ? p.selFill : p.hover))
            }
            .buttonStyle(.plain)
            .opacity(editable && (hovering || isSelected || isExpanded) ? 1 : 0)
            .disabled(!editable)
            .help(isExpanded ? "收起（⌘↩）" : "展开：朗读文本、换一版（⌘↩）")
        }
    }

    private var background: some View {
        let shape = RoundedRectangle(cornerRadius: Metrics.rowRadius + 1, style: .continuous)
        let fill: Color = isPlaying ? p.accent.opacity(0.14)
            : segment.status == .failed ? p.red.opacity(0.06) : ((isSelected || hovering) ? p.hover : .clear)
        let stroke: Color = isPlaying ? p.accent.opacity(0.45) : (isSelected ? p.line : .clear)
        return shape.fill(fill).overlay(shape.strokeBorder(stroke, lineWidth: 1))
    }

    private func regenerate() {
        Task { await model.renderer?.regenerate(segment.id) }
    }

    private func toggleDrawer() {
        store.selectedSegmentID = segment.id
        store.expandedSegmentID = isExpanded ? nil : segment.id
    }
}

/// 行内编辑框：回车提交，Esc 取消。
private struct InlineEditor: View {
    @Environment(\.palette) private var p
    let initial: String
    let onCommit: (String) -> Void
    let onCancel: () -> Void
    @State private var draft = ""
    @FocusState private var focused: Bool

    var body: some View {
        TextField("", text: $draft, axis: .vertical)
            .textFieldStyle(.plain)
            .font(.system(size: 14))
            .focused($focused)
            .padding(.horizontal, 8).padding(.vertical, 5)
            .background(RoundedRectangle(cornerRadius: 7).fill(p.field))
            .overlay(RoundedRectangle(cornerRadius: 7).strokeBorder(p.accent.opacity(0.7)))
            .onSubmit { onCommit(draft) }
            .onExitCommand { onCancel() }
            .onAppear {
                draft = initial
                focused = true
            }
    }
}
