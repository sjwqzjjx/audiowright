// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 审核时可预演两个角色互换。确认后使用项目实际声音，云端音色只在本机临时代读。
struct SceneAudition: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    let casting: CastingStore
    let chapter: Int64
    var focus: Int64?
    @State private var rows: [SegmentInfo] = []
    @State private var speakers: [Int64: String] = [:]
    @State private var instructions: [Int64: String] = [:]
    @State private var version: Int64?
    @State private var start = 0
    @State private var end = 0
    @State private var a = ""
    @State private var b = ""
    @State private var error: String?
    private var store: ProjectStore { casting.store }
    private var reviewing: Bool { casting.phase == .review }
    private var selected: ArraySlice<SegmentInfo> { rows.isEmpty ? [] : rows[start...end] }

    private var confirmations: [Int64: String] {
        var changes: [Int64: String] = [:]
        let names = Set(casting.availableSpeakers)
        for row in selected where !row.speakerLocked && casting.corrections[row.id] == nil {
            guard let raw = speakers[row.id], !casting.rejected.contains(raw) else { continue }
            let name = speaker(row)
            if names.contains(name) { changes[row.id] = name }
        }
        return changes
    }

    private var swaps: [Int64: String] {
        guard !a.isEmpty, !b.isEmpty, a != b else { return [:] }
        return confirmations.compactMapValues { name in
            if name == a { return b }
            if name == b { return a }
            return nil
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text(reviewing ? "整段复核" : "确认后的首场试听").font(.headline)
                Spacer()
                Button("关闭") { dismiss() }.keyboardShortcut(.cancelAction)
            }
            Text("试听最多 30 秒。新角色和云端声音使用本机音色代读，不改变正式配音。")
                .font(.callout).foregroundStyle(.secondary)
            if let error { Text(error).foregroundStyle(.red) }
            else if rows.isEmpty { ProgressView() }
            else {
                if reviewing {
                    HStack {
                        role("甲", $a)
                        role("乙", $b)
                        Text("互换 \(swaps.count) 句")
                    }
                }
                lines
                HStack {
                    listen("A · 当前方案", swapped: false)
                    if reviewing {
                        listen("B · 互换后", swapped: true).disabled(swaps.isEmpty)
                        Spacer()
                        Button("确认 A 并试听") {
                            guard let version, version == casting.reviewVersion else { return }
                            casting.stageSwap(confirmations, version: version)
                            model.voicePreview.stop()
                            // 审核阶段还没应用：不算“确认后的首场试听”
                            play(swapped: false, confirmed: Self.recordsFirstScene(reviewing: reviewing))
                        }.disabled(version != casting.reviewVersion || confirmations.isEmpty)
                        Button("采用 B 并冻结") {
                            if let version { casting.stageSwap(swaps, version: version) }
                            dismiss()
                        }.disabled(version != casting.reviewVersion || swaps.isEmpty)
                    }
                }
                if let text = model.voicePreview.errorText { Text(text).foregroundStyle(.orange) }
            }
        }
        .padding(20).frame(width: 680, height: 520)
        .task { await load() }
        .onDisappear { model.voicePreview.stop() }
    }

    private var lines: some View {
        let changes = swaps
        return ScrollViewReader { proxy in
            List(rows.indices, id: \.self) { i in
                let row = rows[i]
                let current = speaker(row)
                HStack {
                    if reviewing {
                        Button("起") { start = i; end = max(i, end) }
                        Button("止") { end = i; start = min(i, start) }
                    }
                    Text(casting.reviewNames(current)).frame(width: 70, alignment: .leading)
                    if let alternate = changes[row.id] {
                        Text("→ \(casting.reviewNames(alternate))").foregroundStyle(.orange)
                    }
                    else if row.speakerLocked || casting.corrections[row.id] != nil { Image(systemName: "lock") }
                    Text(row.textSpoken).lineLimit(3)
                }.controlSize(.small).padding(.vertical, 3).opacity((start...end).contains(i) ? 1 : 0.5).id(i)
            }.onAppear { proxy.scrollTo(start, anchor: .top) }
        }
    }

    private func role(_ label: String, _ value: Binding<String>) -> some View {
        HStack(spacing: 4) {
            Text(label)
            NamePickButton(title: value.wrappedValue.isEmpty ? "选择角色" : casting.reviewNames(value.wrappedValue),
                           current: value.wrappedValue, choices: casting.speakerChoices) { value.wrappedValue = $0.id }
        }
    }

    private func speaker(_ row: SegmentInfo) -> String {
        if let correction = casting.corrections[row.id] { return correction }
        if let name = speakers[row.id], !casting.rejected.contains(name) {
            var dest = name
            var visited = Set<String>()
            while visited.insert(dest).inserted, let into = casting.mergedInto[dest] {
                dest = into
            }
            return dest
        }
        return store.character(row.characterId)?.name ?? "旁白"
    }

    private func listen(_ title: String, swapped: Bool) -> some View {
        let key = swapped ? "scene-b" : "scene-a"
        let player = model.voicePreview
        let active = player.loadingID == key || player.playingID == key
        return Button(active ? "停止" : title) {
            play(swapped: swapped, confirmed: Self.recordsFirstScene(reviewing: reviewing))
        }
    }

    /// 首场试听（选角到第一次听到）只在应用之后的试听里记，审核阶段的试听口径偏早。
    static func recordsFirstScene(reviewing: Bool) -> Bool { !reviewing }

    private func play(swapped: Bool, confirmed: Bool) {
        let key = swapped ? "scene-b" : "scene-a"
        model.player?.stop()
        model.preview.stop()
        let changes = swapped ? swaps : [:]
        // A/B 共用按原出场顺序选出的代读音色，互换时只换角色，不重新挑声音。
        let voices = casting.auditionVoices(for: [a, b] + selected.prefix(24).map(speaker))
        casting.hear(voices)
        let requests = selected.prefix(24).map { row in
            let name = changes[row.id] ?? speaker(row)
            let preferred = row.voiceOverride ?? store.characters.first { $0.name == name }?.voiceId
            let voice = preferred.flatMap { id in VoiceCatalog.all.first { $0.id == id }?.id }
                ?? voices[name] ?? casting.localVoice(for: name)
            return TtsRequest(text: VoicePreview.auditionText(row.textSpoken), voiceId: voice, language: row.lang,
                              seed: 1, instruct: instructions[row.id])
        }
        model.voicePreview.audition(requests, key: key) { if confirmed { casting.heardScene() } }
    }

    private func load() async {
        let project = store.project, ch = chapter, draft = reviewing
        do {
            let data = try await Task.detached {
                let version = try project.reviewVersion()
                let items = try project.segments(chapterId: ch, offset: 0, limit: draft ? UInt32.max : 100)
                    .filter { ($0.kind == .dialogue || $0.kind == .narration) && !$0.textSpoken.isEmpty }
                let map = draft ? try project.draftSpeakers(chapterId: ch) : [:]
                let boundaries = Set(try project.scenes(chapterId: ch).compactMap(\.start))
                var prompts: [Int64: String] = [:]
                for item in items where item.emotion != nil {
                    prompts[item.id] = try project.auditionInstruct(id: item.id)
                }
                return (version, items, map, boundaries, prompts, try project.reviewVersion())
            }.value
            guard data.0 == data.5, !draft || data.0 == casting.reviewVersion else {
                error = "版本已变化，请重新加载审核。"
                return
            }
            guard !data.1.isEmpty else { error = "本章没有可试听的台词。"; return }
            version = data.0
            rows = data.1
            speakers = data.2
            instructions = data.4
            let index = rows.firstIndex { $0.id == focus } ?? 0
            start = max(0, index - 4)
            end = draft ? min(rows.count - 1, index + 6) : rows.count - 1
            if let previous = rows.indices.last(where: { $0 <= index && data.3.contains(rows[$0].id) }) {
                start = max(start, previous)
            }
            if let boundary = rows.indices.first(where: { $0 > index && data.3.contains(rows[$0].id) }) {
                end = min(end, boundary - 1)
            }
            let available = casting.availableSpeakers, known = Set(available)
            let names = selected.compactMap { speakers[$0.id] }.filter(known.contains)
            a = names.first ?? available.first ?? ""
            b = names.first { $0 != a } ?? available.first { $0 != a } ?? ""
        } catch { self.error = CoreErrorText.message(error) }
    }
}

extension CastingStore {
    /// 先给全书角色排好，再取本次试听的子集，切换场景不改变声音。不要的、并走的角色不占声音。
    func auditionVoices(for names: [String], fixed: [LibraryVoice]? = nil) -> [String: String] {
        let pool = fixed ?? VoiceCatalog.assignable(language: store.summary.language)
        let known = review?.characters ?? []
        let gone = rejected.union(acceptedMerges.map(\.from))
        let roster = known.filter { !gone.contains($0.name) }
        let listed = Set(roster.map(\.name))
        let usable = Set(pool.map(\.id))
        let bound = store.characters.filter { !listed.contains($0.name) }.map(voiceRole).filter { $0.voiceId != nil }
        let main = roster.map { voiceRole($0, usable) }
        var result = assignLibraryVoices(roles: bound + main, voices: pool, narrator: store.voiceID)
        for role in main { if let voice = role.voiceId { result[role.name] = voice } }
        var extra: [VoiceRole] = []
        for name in Set(names).sorted() where !name.isEmpty && result[name] == nil {
            let existing = store.characters.first { $0.name == name }
            if let voice = existingVoice(name) {
                result[name] = voice
            } else if existing?.isNarrator == true {
                result[name] = store.voiceID
            } else if let role = known.first(where: { $0.name == name }) {
                extra.append(voiceRole(role, usable))
            } else if let existing {
                extra.append(voiceRole(existing))
            } else if let new = added.first(where: { $0.name == name }) {
                extra.append(VoiceRole(name: name, gender: new.gender, age: new.age, lineCount: UInt32(addedLineCount(name)),
                                       voiceId: heard[name].flatMap { usable.contains($0) ? $0 : nil }))
            } else {
                result[name] = store.voiceID
            }
        }
        for role in extra { if let voice = role.voiceId { result[role.name] = voice } }
        if !extra.isEmpty {
            let taken = main.map { role in
                var role = role
                role.voiceId = result[role.name]
                return role
            }
            result.merge(assignLibraryVoices(roles: bound + taken + extra, voices: pool, narrator: store.voiceID)) { old, _ in old }
        }
        return result.filter { names.contains($0.key) }
    }

    /// 已配的声音。云端声音不能在本机试听，另挑一个代读。
    private func existingVoice(_ name: String) -> String? {
        store.characters.first { $0.name == name }?.voiceId.flatMap { $0.hasPrefix("volc:") ? nil : $0 }
    }

    private func voiceRole(_ role: ReviewCharacter, _ usable: Set<String>) -> VoiceRole {
        let kept = heard[role.name].flatMap { usable.contains($0) ? $0 : nil }
        return VoiceRole(name: role.name, gender: role.gender, age: role.age, lineCount: role.lineCount,
                         voiceId: existingVoice(role.name) ?? kept)
    }

    private func voiceRole(_ role: CharacterInfo) -> VoiceRole {
        VoiceRole(name: role.name, gender: role.gender, age: role.age, lineCount: role.lineCount,
                  voiceId: existingVoice(role.name))
    }

    func localVoice(for name: String) -> String {
        auditionVoices(for: [name])[name] ?? store.voiceID
    }
}
