// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 预览与执行共用同一个操作，包括选择范围、参数和预览时的工程修订号。
enum RefineAction: Equatable, Sendable {
    case reading(Int64?, String, String?)
    case swap(Int64, Int64, Int64, Int64)

    func run(_ project: Project, preview: Bool, revision: Int64) throws -> UInt32 {
        switch self {
        case let .reading(role, term, reading):
            try project.changeReading(role: role, term: term, reading: reading, preview: preview, revision: revision)
        case let .swap(start, end, a, b):
            try project.swapSpeakers(first: start, last: end, a: a, b: b, preview: preview, revision: revision)
        }
    }
}

private struct PreviewChange: View {
    @Environment(AppModel.self) private var model
    let session: EditingSession
    let action: RefineAction
    let label: String
    @State private var result: (RefineAction, Int64, UInt32)?

    var body: some View {
        HStack {
            Button("预览影响") {
                let operation = action
                Task {
                    session.message = nil
                    result = nil
                    if let data = await session.store.write({ project in
                        let rev = try project.editStatus().revision
                        return (operation, rev, try operation.run(project, preview: true, revision: rev))
                    }) { result = data } else { session.message = session.store.banner }
                }
            }
            if let (op, rev, count) = result, op == action {
                Text("将改变 \(count) 句").monospacedDigit()
                Button(label) {
                    result = nil
                    Task { await session.edit(model) { _ = try op.run($0, preview: false, revision: rev) } }
                }.buttonStyle(.borderedProminent)
            }
        }
        .onChange(of: session.history?.revision) { _, _ in result = nil }
    }
}

struct ReadingEditor: View {
    let session: EditingSession
    @State private var role: Int64?
    @State private var term = ""
    @State private var reading = ""
    @State private var remove = false

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("发音优先级为人工朗读稿、角色词典、全书词典。原文保持不变。")
                .font(.callout).foregroundStyle(.secondary)
            Picker("适用范围", selection: $role) {
                Text("全书").tag(nil as Int64?)
                ForEach(session.store.characters, id: \.id) { Text($0.name).tag(Optional($0.id)) }
            }
            TextField("原词", text: $term)
            TextField("读法", text: $reading).disabled(remove)
            Toggle("删除这条读法", isOn: $remove)
            PreviewChange(session: session, action: .reading(role, term, remove ? nil : reading),
                          label: remove ? "确认删除" : "保存词条")
                .disabled(term.isEmpty || (!remove && reading.isEmpty))
            Divider()
            Text("已保存的词条（\(session.rules.count)）").font(.headline)
            ForEach(session.rules, id: \.self) { rule in
                Button {
                    role = rule.characterId
                    term = rule.term
                    reading = rule.reading
                    remove = false
                } label: {
                    HStack {
                        Text(rule.term)
                        Image(systemName: "arrow.right")
                        Text(rule.reading)
                        Spacer()
                        Text(session.store.character(rule.characterId)?.name ?? "全书").foregroundStyle(.secondary)
                    }.contentShape(Rectangle())
                }.buttonStyle(.plain)
            }
        }
    }
}

struct PerformanceEditor: View {
    @Environment(AppModel.self) private var model
    let session: EditingSession
    let line: SegmentInfo
    @State private var mode: Performance = .natural
    @State private var role: Int64?
    @State private var left: Int64?
    @State private var right: Int64?

    private var cast: [CharacterInfo] { session.store.characters.filter { !$0.isNarrator } }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if line.kind == .dialogue { Text("本句保护").font(.headline) }
            if line.kind == .dialogue, let info = session.identity {
                HStack {
                    Button(line.speakerLocked ? "解锁说话人" : "锁定说话人") {
                        lock(!line.speakerLocked, info.emotionLocked)
                    }
                    Button(info.emotionLocked ? "解锁情绪" : "锁定情绪") {
                        lock(line.speakerLocked, !info.emotionLocked)
                    }
                }
            }
            if let (first, last) = session.range {
                Divider()
                Text("调整选区内的表演幅度").font(.headline)
                Picker("角色", selection: $role) {
                    Text("所有对白").tag(nil as Int64?)
                    ForEach(cast, id: \.id) { Text($0.name).tag(Optional($0.id)) }
                }
                Picker("幅度", selection: $mode) {
                    Text("克制").tag(Performance.restrained)
                    Text("自然").tag(Performance.natural)
                    Text("戏剧化").tag(Performance.dramatic)
                }.pickerStyle(.segmented)
                Button("应用到选区") {
                    let selected = role, value = mode
                    Task {
                        await session.edit(model) {
                            _ = try $0.setPerformance(first: first, last: last, role: selected, mode: value)
                        }
                    }
                }
                Divider()
                Text("互换选区内的两位说话人").font(.headline)
                Text("只互换未锁定的对白。应用后锁定这些句子，可整批撤销。")
                    .foregroundStyle(.secondary).font(.callout)
                choice("甲", $left)
                choice("乙", $right)
                if let left, let right, left != right {
                    PreviewChange(session: session, action: .swap(first, last, left, right), label: "互换并锁定")
                }
            }
        }
        .onChange(of: session.identity, initial: true) { _, value in
            switch value?.performance {
            case "restrained": mode = .restrained
            case "dramatic": mode = .dramatic
            default: mode = .natural
            }
        }
        .onChange(of: line.id, initial: true) { _, _ in
            left = cast.first { $0.id == line.characterId }?.id
        }
    }

    private func choice(_ label: String, _ choice: Binding<Int64?>) -> some View {
        HStack {
            Picker(label, selection: choice) {
                Text("选择角色").tag(nil as Int64?)
                ForEach(cast, id: \.id) { Text($0.name).tag(Optional($0.id)) }
            }
            if let id = choice.wrappedValue, let voice = session.store.character(id)?.voiceId,
               VoiceCatalog.choices(language: session.store.summary.language, localOnly: true).contains(where: { $0.id == voice }) {
                Button("试读本句") {
                    model.voicePreview.toggle(voiceID: voice, language: session.store.summary.language,
                                              text: line.textSpoken, key: "refine-\(id)")
                }
            }
        }
    }

    private func lock(_ speaker: Bool, _ emotion: Bool) {
        let id = line.id
        Task { await session.edit(model) { try $0.setEditLocks(id: id, speaker: speaker, emotion: emotion) } }
    }
}
