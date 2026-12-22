// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

struct SceneEditor: View {
    @Environment(AppModel.self) private var model
    let session: EditingSession
    let line: SegmentInfo
    @State private var place = ""
    @State private var moment = ""
    @State private var people = ""
    @State private var locked = false
    @State private var name = ""
    @State private var from = ""
    @State private var to = ""

    private var scene: SceneInfo? { session.scenes.first { $0.start == line.id } }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(scene == nil ? "从本句开始新场景" : "本句是场景起点").font(.headline)
            Group {
                HStack {
                    TextField("地点", text: $place)
                    TextField("时间", text: $moment)
                }
                TextField("出场人物", text: $people)
            }.disabled(scene?.locked == true)
            HStack {
                Toggle("锁定边界", isOn: $locked)
                Button(scene == nil ? "划分场景" : "保存场景") {
                    let id = line.id, p = place, t = moment, cast = people, lock = locked
                    Task {
                        await session.edit(model) {
                            try $0.saveScene(start: id, place: p, moment: t, people: cast, locked: lock)
                        }
                    }
                }
                if let scene {
                    Button("并入上一场") {
                        Task { await session.edit(model) { try $0.mergeScene(id: scene.id) } }
                    }.disabled(scene.locked)
                }
            }
            if !session.suggestions.isEmpty {
                Menu("查看候选边界（\(session.suggestions.count)）") {
                    ForEach(session.suggestions, id: \.self) { id in
                        Button(title(id)) { Task { await session.jump(id) } }
                    }
                }
            }
            ForEach(session.scenes, id: \.id) { item in
                HStack {
                    if let start = item.start, let end = item.end {
                        Button(title(start)) { Task { await session.jump(start) } }.lineLimit(1)
                        Text(item.place).lineLimit(1)
                        Spacer()
                        Button("选中整场") {
                            Task {
                                await session.jump(end)
                                if session.current == end { session.first = start }
                            }
                        }
                    } else {
                        Text("\(item.place) · 起点待定位")
                        Button("移除边界") {
                            Task { await session.edit(model) { try $0.mergeScene(id: item.id) } }
                        }.disabled(item.locked)
                    }
                }.controlSize(.small)
            }
            Divider()
            Text("范围标记").font(.headline)
            TextField("标记名", text: $name)
            HStack {
                TextField("起句字符偏移", text: $from)
                TextField("末句字符偏移", text: $to)
                Button("标记选区") { save(nil) }.disabled(name.isEmpty)
            }
            Text("偏移从 0 开始，留空使用整句。缺少词级时间时按句定位。").font(.caption)
            ForEach(session.anchors, id: \.id) { item in
                HStack {
                    if let start = item.start, let end = item.end {
                        Button(item.name) {
                            Task {
                                await session.jump(end)
                                if session.current == end { session.first = start }
                            }
                        }
                        if item.degraded { Text("已降至句级").foregroundStyle(.orange) }
                    } else { Text("\(item.name) · 待定位").foregroundStyle(.orange) }
                    Spacer()
                    Button("移至选区") { save(item) }
                    Button("删除", role: .destructive) {
                        Task { await session.edit(model) { try $0.deleteAnchor(id: item.id) } }
                    }
                }.controlSize(.small)
            }
        }
        .onChange(of: line.id, initial: true) { _, _ in fill() }
        .onChange(of: scene) { _, _ in fill() }
    }

    private func title(_ id: Int64) -> String {
        guard let s = session.store.segment(id) else { return "定位句子 #\(id)" }
        return "第 \(s.idx + 1) 句 · \(s.textRaw.prefix(12))"
    }

    private func fill() {
        place = scene?.place ?? ""
        moment = scene?.moment ?? ""
        people = scene?.people ?? ""
        locked = scene?.locked ?? false
    }

    private func save(_ anchor: RangeAnchor?) {
        guard let (first, last) = session.range else { return }
        let a = UInt32(from), b = UInt32(to), label = anchor?.name ?? name
        guard (from.isEmpty || a != nil) && (to.isEmpty || b != nil) else {
            session.message = "字符偏移应为非负整数。"
            return
        }
        Task {
            await session.edit(model) {
                try $0.saveAnchor(id: anchor?.id, name: label, first: first, last: last, startOffset: a, endOffset: b)
            }
            if session.message == nil { name = ""; from = ""; to = "" }
        }
    }
}
