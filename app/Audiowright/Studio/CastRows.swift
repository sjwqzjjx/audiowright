// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 选角页里的一行角色：书里的可以换声音、改名，刚识别出的可以勾掉。
struct CastEntryRow: View {
    let store: ProjectStore
    let casting: CastingStore
    let entry: CastEntry
    /// 在当前章说了几句；nil 时只显示全书句数。
    var inChapter: Int?

    var body: some View {
        switch entry {
        case .role(let c): CharacterRow(store: store, character: c, inChapter: inChapter)
        case .found(let c): FoundRow(store: store, casting: casting, character: c, inChapter: inChapter)
        }
    }

}

/// 台词数：本章角色显示本章的，悬停看全书的。
private struct LineCount: View {
    @Environment(\.palette) private var p
    let book: UInt32
    let chapter: Int?

    var body: some View {
        Text(chapter.map { "本章 \($0) 句" } ?? "\(book) 句").font(.system(size: 11).monospacedDigit())
            .foregroundStyle(p.text3).lineLimit(1).fixedSize().help("全书 \(book) 句")
    }
}

/// 选角刚识别出、还没应用的角色。
private struct FoundRow: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let store: ProjectStore
    let casting: CastingStore
    let character: ReviewCharacter
    let inChapter: Int?

    var body: some View {
        let c = character
        let kept = !casting.rejected.contains(c.name)
        HStack(alignment: .top, spacing: 8) {
            Toggle("", isOn: Binding(get: { kept }, set: { _ in casting.toggleReject(c.name) }))
                .toggleStyle(.checkbox).labelsHidden().help(kept ? "保留这个新角色" : "不要这个角色")
                .accessibilityLabel("保留\(c.displayName)")
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(c.displayName).font(.system(size: 12.5, weight: .semibold)).strikethrough(!kept)
                    Text("新").font(.system(size: 10, weight: .bold)).foregroundStyle(p.accent)
                    LineCount(book: c.lineCount, chapter: inChapter)
                }
                if let into = casting.mergedInto[c.name] {
                    Text("并进“\(casting.reviewNames(into))”").font(.system(size: 11)).foregroundStyle(p.amber)
                }
                let about = [c.gender.label, c.age.label, c.description].filter { !$0.isEmpty }.joined(separator: " · ")
                if !about.isEmpty { Text(about).font(.system(size: 11)).foregroundStyle(p.text3).lineLimit(2) }
            }
            Spacer(minLength: 4)
            if let sample = c.sampleSegmentId {
                AuditionButton(isPlaying: model.voicePreview.playingID == "review-\(c.name)", size: 26,
                               help: "用 \(c.displayName) 的一句台词试听") {
                    let voice = casting.localVoice(for: c.name)
                    casting.hear([c.name: voice])
                    Task { await CharacterVoices.audition(model: model, store: store, segmentID: sample, voiceID: voice,
                                                          key: "review-\(c.name)") }
                }
            }
        }
        .disabled(casting.applying || casting.phase != .review)
    }
}

/// 书里的角色：换声音、改名、用真实台词试听。
private struct CharacterRow: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let store: ProjectStore
    let character: CharacterInfo
    let inChapter: Int?
    @State private var renaming = false

    /// “女 · 青年”；都不知道时 nil。
    private static func traits(_ c: CharacterInfo) -> String? {
        let parts = [c.gender.label, c.age.label].filter { !$0.isEmpty }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }

    var body: some View {
        let c = character
        let voice = VoiceCatalog.option(c.shownVoiceID(book: store.voiceID))
        let key = "char-\(c.id)"
        return VStack(alignment: .leading, spacing: 5) {
            HStack(spacing: 6) {
                VoiceBall(color: p.role(store.colorIndex(of: c.id)), size: 12)
                Text(c.name).font(.system(size: 12.5, weight: .semibold))
                if !c.isNarrator {
                    Button { renaming.toggle() } label: {
                        Text("改名").font(.system(size: 11, weight: .medium)).foregroundStyle(p.accent)
                            .fixedSize().frame(height: 20).contentShape(Rectangle())
                    }
                    .buttonStyle(.plain).help("全书一起改名")
                    .accessibilityLabel("给\(c.name)全书改名")
                }
                if let traits = Self.traits(c) {
                    Text(traits).font(.system(size: 11)).foregroundStyle(p.text3).help("AI 推断的性别和年龄段")
                }
                // 旁白不按台词计数（旁白句不归到角色），不显示“0 句”
                if !c.isNarrator {
                    LineCount(book: c.lineCount, chapter: inChapter)
                }
                Spacer()
                if !c.isNarrator, let confidence = c.avgConfidence {
                    Text("置信 \(Int((confidence * 100).rounded()))%").font(.system(size: 11).monospacedDigit())
                        .foregroundStyle(confidence < 0.6 ? p.amber : p.text3)
                        .help("AI 判给这个角色的台词的平均把握；偏低时建议逐句检查说话人")
                }
            }
            if renaming {
                if let reason = model.renameBlockedReason {
                    Text(reason).font(.system(size: 11)).foregroundStyle(p.amber)
                        .fixedSize(horizontal: false, vertical: true)
                } else {
                    RenameCharacterForm(character: c) { renaming = false }
                }
            }
            HStack(spacing: 6) {
                DropdownField(title: c.isNarrator || c.voiceId != nil ? voice.name : "跟随旁白（\(voice.name)）",
                              ball: p.role(voice.colorIndex),
                              items: VoiceCatalog.fixedChoices(language: store.summary.language),
                              group: \.group, label: { "\($0.name) · \($0.detail)" }) { v in
                    Task {
                        await model.previewSwitch(c.isNarrator ? .narrator(voiceId: v.id)
                                                  : .character(characterId: c.id, voiceId: v.id))
                    }
                }
                .disabled(VoiceCatalog.fixedChoices(language: store.summary.language).isEmpty)
                let held = model.renderer?.isHeldForCasting == true
                AuditionButton(isPlaying: model.voicePreview.playingID == key, size: 30,
                               help: voice.isCloud ? "云端声音不能在本机试听"
                                   : held ? "选角进行中，暂时不能试听" : "用 \(c.name) 的一句台词试听") {
                    Task {
                        let sample = await store.write { try $0.characterSampleSegment(characterId: c.id) }
                        guard let id = sample.flatMap({ $0 }) else {
                            model.voicePreview.toggle(voiceID: voice.id, language: store.summary.language, key: key)
                            return
                        }
                        await CharacterVoices.audition(model: model, store: store, segmentID: id, voiceID: voice.id, key: key)
                    }
                }
                .disabled(voice.isCloud || held)
            }
        }
    }
}

/// 角色试听：取这句台词的朗读文本，用指定声音合成。
@MainActor
enum CharacterVoices {
    static func audition(model: AppModel, store: ProjectStore, segmentID: Int64, voiceID: String, key: String) async {
        let text = await store.write { try $0.segment(id: segmentID).textSpoken }
        model.voicePreview.toggle(voiceID: voiceID, language: store.summary.language, text: text, key: key)
    }

}

extension Gender {
    var label: String {
        switch self {
        case .male: "男"
        case .female: "女"
        case .unknown: ""
        }
    }
}

extension AgeGroup {
    var label: String {
        switch self {
        case .child: "儿童"
        case .young: "青年"
        case .adult: "中年"
        case .elder: "老年"
        case .unknown: ""
        }
    }
}
