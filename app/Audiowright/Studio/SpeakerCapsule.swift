// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 句子行里的说话人胶囊：角色色板配色；置信度低于 0.8 黄色提示复核；手动改过的带锁。
/// 点开是菜单：改成某个角色（改后锁定），以及两个批量操作（本章同一说话人的台词、本章同一规则候选的台词）。
struct SpeakerCapsule: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let store: ProjectStore
    let segment: SegmentInfo
    @State private var candidate: String?
    @State private var loadedCandidate = false

    static let lowConfidence: Float = 0.8

    private var speaker: CharacterInfo? { store.character(segment.characterId) }
    private var low: Bool { !segment.speakerLocked && segment.confidence < Self.lowConfidence }
    private var color: Color { low ? p.amber : p.role(store.colorIndex(of: segment.characterId)) }
    private var others: [CharacterInfo] { store.characters.filter { $0.id != segment.characterId } }

    var body: some View {
        Menu {
            Section("改成") {
                ForEach(store.characters, id: \.id) { c in
                    Button(c.id == segment.characterId ? "✓ \(c.name)" : c.name) { change(to: c.id) }
                }
            }
            if let speaker, !others.isEmpty {
                Menu("本章所有“\(speaker.name)”的台词改为") {
                    ForEach(others, id: \.id) { c in Button(c.name) { reassign(from: speaker.id, to: c.id) } }
                }
            }
            if let candidate {
                Menu("本章写着“\(candidate)”的台词都改为") {
                    ForEach(store.characters, id: \.id) { c in Button(c.name) { assignPattern(candidate, to: c.id) } }
                }
            }
        } label: {
            HStack(spacing: 4) {
                if segment.speakerLocked { Image(systemName: "lock.fill").font(.system(size: 8, weight: .bold)) }
                Text(speaker?.name ?? "未知").font(.system(size: 12, weight: .semibold)).lineLimit(1)
            }
            .foregroundStyle(color)
            .padding(.horizontal, 8).frame(height: 22)
            .background(Capsule().fill(color.opacity(0.14)))
            .overlay(Capsule().strokeBorder(color.opacity(low ? 0.8 : 0.35), lineWidth: 1))
            .contentShape(Capsule())
        }
        .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
        .help(help)
        .onHover { inside in if inside { loadCandidate() } }
    }

    private var help: String {
        if segment.speakerLocked { return "说话人手动改过（已锁定，选角和批量改不会动它）" }
        if low { return "置信度 \(Int(segment.confidence * 100))%，建议复核；点开改说话人" }
        return "点开改说话人"
    }

    private func loadCandidate() {
        guard !loadedCandidate else { return }
        loadedCandidate = true
        Task { candidate = await store.ruleCandidate(segment.id) }
    }

    private func change(to id: Int64) {
        Task {
            await store.setSpeaker(segment.id, to: id)
            model.afterEdit()
        }
    }

    private func reassign(from: Int64, to: Int64) {
        Task {
            _ = await store.reassignInChapter(from: from, to: to)
            model.afterEdit()
        }
    }

    private func assignPattern(_ candidate: String, to: Int64) {
        Task {
            _ = await store.assignRulePattern(candidate, to: to)
            model.afterEdit()
        }
    }
}
