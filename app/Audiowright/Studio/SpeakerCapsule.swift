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
            guard store === model.project else { return }
            await model.changeSpeaker(of: segment.id, to: id)
        }
    }

    private func reassign(from: Int64, to: Int64) {
        previewChapter(from: from, candidate: nil, to: to)
    }

    private func assignPattern(_ candidate: String, to: Int64) {
        previewChapter(from: nil, candidate: candidate, to: to)
    }

    private func previewChapter(from: Int64?, candidate: String?, to: Int64) {
        guard let chapter = store.selectedChapterID else { return }
        Task {
            guard let (revision, ids) = await store.write({ project in
                (try project.editStatus().revision,
                 try project.speakerSwitchIds(chapterId: chapter, from: from, candidate: candidate))
            }), store === model.project, chapter == store.selectedChapterID else { return }
            guard !ids.isEmpty else { model.voiceFailure = "本章没有符合条件的未锁定台词。"; return }
            await model.previewSwitch(.speaker(segmentIds: ids, characterId: to), expected: revision)
        }
    }
}

extension AppModel {
    /// 连续纠错时不打断：不产生云端费用的单句直接改，可从精修历史撤销。要花钱才先确认。
    func changeSpeaker(of segment: Int64, to character: Int64) async {
        guard let store = project else { return }
        let core = store.project, fallback = store.voiceID, price = settings.volcPriceMicro
        let change = VoiceSwitch.speaker(segmentIds: [segment], characterId: character)
        let plan = try? await Task.detached {
            try core.previewVoiceSwitch(change: change, voiceIdDefault: fallback, priceMicroYuanPer10kChars: price)
        }.value
        guard store === project else { return }
        guard let plan, plan.changed, plan.cloud.segments == 0 else { return await previewSwitch(change) }
        await store.setSpeaker(segment, to: character)
        afterEdit()
    }
}
