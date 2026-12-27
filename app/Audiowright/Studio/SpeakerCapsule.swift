// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 句子行里的说话人胶囊：角色色板配色；置信度低于 0.8 黄色提示复核；手动改过的带锁。
/// 点开选人：只改这一句（改后锁定），或本章同一说话人的台词、本章同一规则候选的台词一起改。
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

    /// 改哪些句子。
    private enum Scope: Hashable { case line, speaker, tag }
    @State private var open = false
    @State private var scope = Scope.line

    var body: some View {
        Button { open = true } label: {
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
        .buttonStyle(.plain).fixedSize()
        .help(help)
        .popover(isPresented: $open, arrowEdge: .bottom) { chooser }
    }

    private var chooser: some View {
        VStack(alignment: .leading, spacing: 0) {
            Picker("", selection: $scope) {
                Text("只改这一句").tag(Scope.line)
                if let speaker { Text("本章所有“\(speaker.name)”的台词").tag(Scope.speaker) }
                if let candidate { Text("本章写着“\(candidate)”的台词").tag(Scope.tag) }
            }
            .pickerStyle(.radioGroup).labelsHidden().font(.system(size: 12))
            .padding([.horizontal, .top], 10)
            NameList(choices: NameChoice.characters(store.characters), current: segment.characterId.map(String.init)) { c in
                open = false
                guard let id = Int64(c.id) else { return }
                apply(id)
            }
        }
        .onAppear {
            scope = .line
            loadCandidate()
        }
    }

    private func apply(_ id: Int64) {
        switch scope {
        case .line: change(to: id)
        case .speaker:
            if let speaker, speaker.id != id { reassign(from: speaker.id, to: id) }
        case .tag:
            if let candidate { assignPattern(candidate, to: id) }
        }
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
