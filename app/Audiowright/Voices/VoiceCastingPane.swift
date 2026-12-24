// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

struct VoiceTrial {
    let revision: Int64
    let plans: [VoiceAssignmentPlan]
    let labels: [String]
    let lines: [Int64: SegmentInfo]
    let candidates: [String: VoiceInfo]

    static func make(_ project: Project, voices: [VoiceInfo], playable: [VoiceInfo] = [], swapped: Bool, reconsider: [Int64] = [],
                     defaultVoice: String? = nil) throws -> Self {
        let revision = try project.editStatus().revision
        let options = try project.recastVoicePlans(availableVoices: voices, localOnly: true, reconsider: reconsider,
                                                   voiceIdDefault: defaultVoice)
        let plans = swapped ? [options.localSwap, options.greedy] : [options.greedy, options.localSwap]
        var lines: [Int64: SegmentInfo] = [:]
        for role in plans[0].roles.prefix(3) {
            if let id = try project.characterSampleSegment(characterId: role.characterId) {
                lines[role.characterId] = try project.segment(id: id)
            }
        }
        guard try project.editStatus().revision == revision else { throw StudioFailure("角色已改变，请重新试配。") }
        return Self(revision: revision, plans: plans, labels: swapped ? ["局部交换", "贪心"] : ["贪心", "局部交换"],
                    lines: lines, candidates: Dictionary((voices + playable).map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first }))
    }

    @MainActor func requests(_ index: Int) -> [TtsRequest] {
        plans[index].roles.prefix(3).compactMap { role in
            guard let voice = role.voiceId, candidates[voice]?.engine == .local,
                  let line = lines[role.characterId] else { return nil }
            return TtsRequest(text: VoicePreview.auditionText(line.textSpoken), voiceId: voice,
                              language: line.lang, seed: 1)
        }
    }
}

struct VoiceCastingPane: View {
    let studio: VoiceStudio
    @State private var trial: VoiceTrial?
    @State private var scores = Array(repeating: Array(repeating: 0, count: 4), count: 2)
    @State private var revealed = false
    @State private var reconsider = Set<Int64>()
    @State private var role: Int64?
    @State private var old = ""
    @State private var voice = ""
    private var model: AppModel { studio.model }
    private var choices: [VoiceOption] {
        VoiceCatalog.fixedChoices(language: model.project?.summary.language ?? "zh")
    }

    var body: some View {
        if choices.isEmpty {
            VStack {
                ContentUnavailableView("暂无可用的克隆声音", systemImage: "waveform")
                    .fixedSize(horizontal: false, vertical: true)
                Button("前往声音库") { studio.page = .library }
            }
            .frame(maxWidth: .infinity)
            .containerRelativeFrame(.vertical) { height, _ in height * 0.8 }
        } else if let store = model.project {
            Text("全书试配 · \(store.summary.title)").font(.title3.bold())
            if store.narrationMode == .single {
                Text("当前为单人朗读。切换为多人演播后，角色声音才会生效。").foregroundStyle(.secondary)
            }
            manual(store)
                .onChange(of: choices, initial: true) { _, items in
                    if !items.contains(where: { $0.id == voice }) { voice = items.first?.id ?? "" }
                }
            Divider()
            let bound = store.characters.filter { !$0.isNarrator && $0.voiceId != nil }
            if !bound.isEmpty {
                DisclosureGroup("允许重新试配的已绑定角色 · 已选 \(reconsider.count) 人") {
                    ForEach(bound, id: \.id) { role in
                        Toggle("\(role.name) · \(role.lineCount) 句", isOn: Binding(
                            get: { reconsider.contains(role.id) },
                            set: { value in
                                trial = nil
                                if value { reconsider.insert(role.id) } else { reconsider.remove(role.id) }
                            }))
                    }
                }
            }
            HStack {
                Button("生成两套本机方案") { compare(store) }
                    .disabled(store.narrationMode == .single)
                if trial != nil {
                    Button(revealed ? "隐藏方案名" : "揭晓方案及冲突") { revealed.toggle() }
                }
                Spacer()
                Button("撤销切换") { Task { await model.undoVoiceSwitch() } }
                    .disabled(model.lastVoiceSwitch == nil || model.switchingVoice)
            }
            Text("按全书台词和同场关系分配，默认保留已有绑定。每组取台词最多的三位角色各一句，跳过缺失或云端声音。")
                .foregroundStyle(.secondary)
            if let trial {
                ForEach(0..<2, id: \.self) { index in group(trial, index) }
            }
        } else { Text("打开项目后可为全书试配声音。") }
    }

    private func manual(_ store: ProjectStore) -> some View {
        let roles = store.characters.filter { !$0.isNarrator }
        let existing = Set(studio.referenced + [store.voiceID]).sorted()
        return VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("新声音")
                DropdownField(title: VoiceCatalog.option(voice).name, detail: VoiceCatalog.option(voice).detail,
                              items: choices, group: \.group, label: { "\($0.name) · \($0.detail)" }) { voice = $0.id }
            }
            HStack {
                Picker("指定角色", selection: $role) {
                    Text("旁白").tag(Int64?.none)
                    ForEach(roles, id: \.id) { Text($0.name).tag(Optional($0.id)) }
                }
                Button("预览角色换声") {
                    Task {
                        await model.previewSwitch(role.map { .character(characterId: $0, voiceId: voice) }
                                                    ?? .narrator(voiceId: voice))
                    }
                }
            }
            HStack {
                Picker("全书替换", selection: $old) {
                    Text("选择已绑定的声音").tag("")
                    ForEach(existing, id: \.self) { id in
                        let v = VoiceCatalog.option(id)
                        Text("\(v.name) · \(v.detail) · \(id.suffix(6))").tag(id)
                    }
                }
                Button("预览全部替换") { Task { await model.previewSwitch(.replace(from: old, to: voice)) } }
                    .disabled(old.isEmpty || old == voice)
            }
        }
    }

    private func compare(_ store: ProjectStore) {
        let project = store.project
        let voices = VoiceCatalog.assignable(studio.records, language: store.summary.language).map {
            let option = VoiceCatalog.option($0.id)
            return VoiceInfo(id: $0.id, engine: .local, displayName: option.name, gender: $0.gender, age: $0.age,
                             languages: [option.language], style: option.name, supportsEmotion: false)
        }
        // 不自动分配的方言声音，已经手动指定给角色的照样能试听。
        let playable = choices.map {
            VoiceInfo(id: $0.id, engine: .local, displayName: $0.name, gender: .unknown, age: .unknown,
                      languages: [$0.language], style: $0.name, supportsEmotion: false)
        }
        let available = voices, narrator = store.voiceID
        let ids = Array(reconsider)
        studio.run("正在比较全书声音分配…") {
            trial = try await Task.detached {
                try VoiceTrial.make(project, voices: available, playable: playable, swapped: Bool.random(), reconsider: ids,
                                    defaultVoice: narrator)
            }.value
            revealed = false
            scores = Array(repeating: Array(repeating: 0, count: 4), count: 2)
        }
    }

    private func group(_ result: VoiceTrial, _ index: Int) -> some View {
        let plan = result.plans[index]
        let key = "blind-\(index)"
        let lines = result.requests(index)
        let changes = plan.roles.compactMap { role -> VoiceSwitchAssignment? in
            guard !role.locked, let voice = role.voiceId else { return nil }
            return VoiceSwitchAssignment(characterId: role.characterId, voiceId: voice)
        }
        return GroupBox {
            VStack(alignment: .leading, spacing: 10) {
                HStack {
                    Text(index == 0 ? "方案 A" : "方案 B").bold()
                    if revealed { Text(result.labels[index]) }
                    Spacer()
                    Button("试听 \(lines.count) 句") { studio.preview.audition(lines, key: key) {} }
                        .disabled(lines.isEmpty)
                    Button("预览应用") {
                        Task { await model.previewSwitch(.batch(assignments: changes), expected: result.revision) }
                    }.disabled(changes.isEmpty)
                }
                HStack {
                    ForEach(Array(["可懂度", "角色辨认", "情绪自然度", "长听疲劳"].enumerated()), id: \.offset) { i, label in
                        Picker(label, selection: $scores[index][i]) {
                            Text("—").tag(0)
                            ForEach(1...5, id: \.self) { Text("\($0)").tag($0) }
                        }
                    }
                }
                Text("本轮评分 1–5，疲劳分越低越好。长听后再评疲劳。").font(.caption).foregroundStyle(.secondary)
                if revealed {
                    Text("相邻撞音 \(plan.adjacentCollisions) 次 · 同场撞音 \(plan.sceneCollisions) 次 · \(changes.count) 个可应用角色")
                    ForEach(plan.roles, id: \.characterId) { role in
                        let voice = role.voiceId.map { VoiceCatalog.option($0).name } ?? "待分配"
                        Text("\(role.name) · \(role.lineCount) 句 → \(voice)\(role.locked ? "（保留）" : "")")
                    }
                    ForEach(Array(plan.conflicts.enumerated()), id: \.offset) { _, conflict in
                        let a = model.project?.character(conflict.characterId)?.name ?? "未知"
                        let b = model.project?.character(conflict.otherCharacterId)?.name ?? ""
                        Text("\(a) \(b) · \(conflict.reason)").foregroundStyle(.orange)
                    }
                }
            }.padding(8)
        }
    }
}
