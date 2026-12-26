// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 选角的两步进度：① 认识全书人物 ② 判断台词。正在进行的一步带进度条和剩余时间。
struct CastingSteps<Lines: View>: View {
    @Environment(\.palette) private var p
    let dossier: DossierStore
    @ViewBuilder var lines: () -> Lines

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let step = dossier.step {
                Text("① 认识全书人物").font(.system(size: 12, weight: .semibold))
                ProgressBar(value: step.fraction, tint: p.amber)
                HStack {
                    Text(step.total == 0 ? "正在通读全书…" : "已认出 \(step.people) 人")
                    Spacer()
                    if let left = dossier.remaining {
                        Text("这一步还要 \(Format.duration(ms: UInt64(max(0, left.components.seconds)) * 1000))")
                    }
                }
                .font(.system(size: 11.5).monospacedDigit()).foregroundStyle(p.text3)
                Text("② 判断台词").font(.system(size: 12)).foregroundStyle(p.text3)
            } else {
                if dossier.ready {
                    Text("① 已认识全书人物").font(.system(size: 12)).foregroundStyle(p.text3)
                    Text("② 判断台词").font(.system(size: 12, weight: .semibold))
                }
                lines()
            }
        }
    }
}

/// 全书人物：改名、改性别年龄、合并、拆开、标记“不是一个人”、处理“可能是同一人”、重新整理。
struct DossierPanel: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let store: ProjectStore
    let casting: CastingStore
    @State private var filter = ""
    @State private var showAll = false
    @State private var editing: Int64?
    @State private var confirmRebuild = false

    /// 默认只列前几位，展开或搜索时才列更多。
    private static let brief = 8

    private var dossier: DossierStore { casting.dossier }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let error = dossier.error { caution(error, color: p.red) }
            if let notice = dossier.notice { caution(notice, color: p.amber) }
            if let affected = dossier.affected { affectedChapters(affected) }
            ForEach(dossier.hints, id: \.self) { hint($0) }
            if dossier.people.count > Self.brief {
                TextField("搜索名字或别名", text: $filter).textFieldStyle(.plain).fieldBox()
            }
            let found = dossier.matches(filter)
            let shown = showAll || !filter.isEmpty ? found : Array(found.prefix(Self.brief))
            LazyVStack(alignment: .leading, spacing: 8) {
                ForEach(shown, id: \.id) { person in
                    PersonRow(casting: casting, person: person, open: editing == person.id) {
                        editing = editing == person.id ? nil : person.id
                    }
                }
            }
            if filter.isEmpty, found.count > Self.brief {
                Button(showAll ? "收起" : "显示全部 \(found.count) 人") { showAll.toggle() }
                    .buttonStyle(.link).controlSize(.small)
            }
            Button("重新整理…") { confirmRebuild = true }
                .buttonStyle(.link).controlSize(.small)
                .disabled(casting.phase != .idle)
                .help(casting.phase == .idle ? "清掉 AI 整理的结果，下次选角时重新认识" : "先应用或放弃这次选角，再重新整理")
                .confirmationDialog("重新认识全书人物？下次选角会重新发送相关片段，你改过的角色保留。", isPresented: $confirmRebuild) {
                    Button("重新整理") { Task { await dossier.rebuild() } }
                }
        }
        .disabled(dossier.busy)
        .onChange(of: store.characters) { Task { await dossier.load() } }
    }

    private func caution(_ text: String, color: Color) -> some View {
        Text(text).font(.system(size: 11.5)).foregroundStyle(color).fixedSize(horizontal: false, vertical: true)
    }

    private func affectedChapters(_ a: DossierStore.Affected) -> some View {
        let chapters = store.chapters.filter { a.chapters.contains($0.id) }
        return DisclosureGroup("“\(a.name)”牵涉 \(chapters.count) 章，已判的台词没有改") {
            VStack(alignment: .leading, spacing: 4) {
                caution("需要的话打开这一章重新选角；不重选就保持现状。", color: p.text3)
                ForEach(chapters, id: \.id) { c in
                    Button(c.displayTitle) { Task { await store.selectChapter(c.id) } }.buttonStyle(.link).lineLimit(1)
                }
                Button("知道了") { dossier.clearAffected() }.controlSize(.small)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .font(.system(size: 11.5))
    }

    private func hint(_ h: PersonHint) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text("“\(h.fromName)”和“\(h.intoName)”可能是同一人").font(.system(size: 12))
            if !h.reason.isEmpty { Text(h.reason).font(.system(size: 11)).foregroundStyle(p.text3) }
            HStack {
                Button("合并到“\(h.intoName)”") { Task { await model.mergePeople(casting, from: h.from, into: h.into) } }
                Button("不是同一人") { Task { await dossier.dismiss(h) } }
            }
            .controlSize(.small)
        }
        .padding(8).frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: 8).fill(p.field))
    }
}

private struct PersonRow: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let casting: CastingStore
    let person: CastingPerson
    let open: Bool
    let toggle: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Button(action: toggle) {
                HStack(spacing: 6) {
                    Text(person.name).font(.system(size: 12.5, weight: .semibold)).strikethrough(person.excluded).lineLimit(1)
                    if person.excluded {
                        Text("不是一个人").font(.system(size: 11)).foregroundStyle(p.text3)
                    } else if person.maybeGroup {
                        Text("像一类人").font(.system(size: 11)).foregroundStyle(p.amber).help("可能指不止一个人，请确认")
                    }
                    Text([person.gender.label, person.age.label].filter { !$0.isEmpty }.joined(separator: " · "))
                        .font(.system(size: 11)).foregroundStyle(p.text3)
                    Spacer(minLength: 4)
                    if person.mentions > 0 {
                        Text("\(person.chapterCount) 章").font(.system(size: 11).monospacedDigit()).foregroundStyle(p.text3)
                            .help("全书提到 \(person.mentions) 次，出现在 \(person.chapterCount) 章")
                    }
                    Image(systemName: "chevron.right").font(.system(size: 9, weight: .bold)).foregroundStyle(p.text3)
                        .rotationEffect(.degrees(open ? 90 : 0))
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("\(open ? "收起" : "修改")\(person.name)")
            if !person.aliases.isEmpty {
                Text("也叫 " + person.aliases.joined(separator: "、")).font(.system(size: 11)).foregroundStyle(p.text3)
                    .lineLimit(open ? nil : 1)
            }
            if open { PersonEditor(casting: casting, person: person).id(person.id) }
        }
    }
}

/// 展开后的修改区。
private struct PersonEditor: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let casting: CastingStore
    let person: CastingPerson
    @State private var name = ""
    @State private var target = ""
    @State private var merging = false
    @State private var problem: DossierStore.RenameResult?

    private var dossier: DossierStore { casting.dossier }
    private var renamed: String? {
        let text = name.trimmingCharacters(in: .whitespacesAndNewlines)
        return text.isEmpty || text == person.name ? nil : text
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if !person.description.isEmpty {
                Text(person.description).font(.system(size: 11.5)).foregroundStyle(p.text2).fixedSize(horizontal: false, vertical: true)
            }
            HStack(spacing: 6) {
                TextField("名字", text: $name).textFieldStyle(.plain).fieldBox().onSubmit(rename)
                    .onChange(of: name) { problem = nil }
                Button("改名", action: rename).disabled(renamed == nil)
            }
            renameProblem
            HStack(spacing: 6) {
                Menu(person.gender.label.isEmpty ? "性别未知" : person.gender.label) {
                    ForEach([Gender.male, .female, .unknown], id: \.self) { g in
                        Button(g.label.isEmpty ? "未知" : g.label) { Task { await dossier.setTraits(person, gender: g) } }
                    }
                }
                Menu(person.age.label.isEmpty ? "年龄未知" : person.age.label) {
                    ForEach([AgeGroup.child, .young, .adult, .elder, .unknown], id: \.self) { a in
                        Button(a.label.isEmpty ? "未知" : a.label) { Task { await dossier.setTraits(person, age: a) } }
                    }
                }
            }
            ForEach(person.merged, id: \.id) { part in
                HStack {
                    Text("已并入“\(part.name)”").font(.system(size: 11.5)).foregroundStyle(p.text2)
                    Button("拆开") { Task { await dossier.split(part) } }.help("以后不再自动合并这两个名字")
                }
            }
            HStack {
                if !person.excluded { Button("合并到…") { merging.toggle() } }
                if person.excluded || person.maybeGroup {
                    Button("是一个人") { Task { await dossier.mark(person, notAPerson: false) } }
                }
                if !person.excluded {
                    Button("不是一个人") { Task { await dossier.mark(person, notAPerson: true) } }
                        .help("例如截错的词，或“执法者”这样的一类人。新台词不再判给它")
                }
            }
            if merging { mergeTargets }
        }
        .controlSize(.small)
        .padding(8).frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: 8).fill(p.field))
        .onAppear { name = person.name }
        .onChange(of: person.name) { name = person.name }
    }

    @ViewBuilder private var renameProblem: some View {
        switch problem {
        case .failed(let reason):
            Text(reason).font(.system(size: 11)).foregroundStyle(p.red).fixedSize(horizontal: false, vertical: true)
        case .taken(let id, let owner):
            Text("这个名字已经属于“\(owner)”。").font(.system(size: 11)).foregroundStyle(p.amber)
            if let id { Button("合并到“\(owner)”") { merge(into: id) } }
        case .renamed, nil: EmptyView()
        }
    }

    private var mergeTargets: some View {
        VStack(alignment: .leading, spacing: 4) {
            TextField("输入要并到谁", text: $target).textFieldStyle(.plain).fieldBox()
            ForEach(dossier.matches(target, excluding: person.id).filter { !$0.excluded }.prefix(6), id: \.id) { other in
                Button("并到“\(other.name)”") { merge(into: other.id) }.buttonStyle(.link)
            }
        }
    }

    private func rename() {
        guard let text = renamed else { return }
        Task {
            let result = await dossier.rename(person.id, to: text)
            problem = result == .renamed ? nil : result
        }
    }

    private func merge(into id: Int64) {
        merging = false
        problem = nil
        Task { await model.mergePeople(casting, from: person.id, into: id) }
    }
}

extension AppModel {
    /// 没有选角任务、两边都已是工程角色时，合并可能要重新合成，走换声音的预览、费用确认和撤销；
    /// 其余情况只改档案。
    func mergePeople(_ casting: CastingStore, from: Int64, into: Int64) async {
        let role = { (id: Int64) in casting.dossier.people.first { $0.id == id }?.characterId }
        if casting.phase == .idle, let a = role(from), let b = role(into) {
            await previewSwitch(.merge(from: a, into: b))
        } else {
            await casting.dossier.merge(from, into: into)
        }
    }
}
