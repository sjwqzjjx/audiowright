// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 检查器 · 选角：任务卡（开始 / 暂停 / 续跑、进度、最近台词、引擎与预计用时）、
/// 待审核（疑点、合并建议、“全部应用”）、本章角色、全书人物、本书角色库。
struct CastingPanel: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let store: ProjectStore
    let casting: CastingStore

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            CollapsibleSection(title: "选角任务", trailing: phaseText) { JobCard(store: store, casting: casting) }
            if casting.phase == .review, let review = casting.review {
                CollapsibleSection(title: "待审核", trailing: "\(casting.recommended.count) 处建议看") {
                    ReviewPanel(store: store, casting: casting, review: review)
                }
            }
            if VoiceCatalog.assignable(language: store.summary.language).isEmpty {
                Button("声音库里没有能自动分配的声音，去添加", systemImage: "waveform.badge.plus") { model.go(.voices) }
                    .buttonStyle(.link)
            }
            ChapterCastSection(store: store, casting: casting)
            if casting.dossier.ready {
                CollapsibleSection(title: "全书人物", trailing: "\(casting.dossier.people.count)", startsOpen: false) {
                    DossierPanel(store: store, casting: casting)
                }
            }
            CastLibrarySection(store: store, casting: casting)
        }
    }

    private var phaseText: String {
        switch casting.phase {
        case .idle: "未开始"
        case .running: "运行中"
        case .paused: "已暂停"
        case .review: "待审核"
        }
    }
}

// MARK: - 任务卡

private struct JobCard: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let store: ProjectStore
    let casting: CastingStore
    @State private var audition = false

    var body: some View {
        @Bindable var casting = casting
        let endpoint = model.settings.castingEndpoint
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 6) {
                AWIcon("cloud-engine", size: 13).foregroundStyle(p.text3)
                Text(casting.isRunning || casting.phase != .idle ? casting.displayEngine : endpoint.label)
                    .font(.system(size: 12, weight: .medium)).lineLimit(1)
                Spacer()
            }
            if casting.phase != .idle, casting.mixesModels {
                Text("续跑时切换过接口、模型或参数（\(casting.displayEngine)）")
                    .font(.system(size: 11.5)).foregroundStyle(p.amber).fixedSize(horizontal: false, vertical: true)
            }
            if let redo = casting.redoNotice {
                Text(redo).font(.system(size: 11.5)).foregroundStyle(p.amber).fixedSize(horizontal: false, vertical: true)
            }
            switch casting.phase {
            case .idle:
                if let chapter = casting.previewChapter {
                    Button("本机试听首场") { audition = true }
                        .sheet(isPresented: $audition) { SceneAudition(casting: casting, chapter: chapter) }
                    if let m = casting.metrics { CastingStatistics(metrics: m, casting: casting, duration: casting.reviewDuration) }
                }
                Text(store.narrationMode == .single
                     ? "现在是单人模式：全书一个声音、不带情绪。选角识别每句台词是谁说的，应用后本书切到多人模式。"
                     : "选角会识别台词的说话人与情绪，保留已锁定的分配。")
                    .font(.system(size: 12)).foregroundStyle(p.text2).fixedSize(horizontal: false, vertical: true)
                firstRunNote
                Toggle("疑点自动复核（实验）", isOn: $casting.reviewConflicts)
                    .toggleStyle(.checkbox).help("每批至多追加一次复核请求，可能增加用量。不会覆盖已冻结台词。")
                Toggle("仅选当前章", isOn: $casting.chapterOnly)
                    .toggleStyle(.checkbox).disabled(store.selectedChapter == nil && !casting.chapterOnly)
                if endpoint.configured {
                    Button { Task { await model.beginCasting() } } label: { Text("开始选角").frame(maxWidth: .infinity) }
                        .buttonStyle(PrimaryButtonStyle(height: 30))
                        .disabled(casting.chapterOnly && store.selectedChapter == nil)
                } else {
                    Text(AppModel.castingNeedsEndpointHint + "；手动指定说话人不受影响。")
                        .font(.system(size: 11.5)).foregroundStyle(p.amber).fixedSize(horizontal: false, vertical: true)
                    Button { model.openSettings(.casting) } label: { Text("去设置").frame(maxWidth: .infinity) }
                        .buttonStyle(GhostButtonStyle(height: 30))
                }
            case .running:
                CastingSteps(dossier: casting.dossier) { progress }
                if let notice = casting.notice {
                    Text(notice).font(.system(size: 11.5)).foregroundStyle(p.amber).fixedSize(horizontal: false, vertical: true)
                }
                if casting.runningElsewhere {
                    Text("这本书正在另一个窗口选角；那边结束后再回来查看。").font(.system(size: 12)).foregroundStyle(p.amber)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Button { casting.pause() } label: { Text("暂停").frame(maxWidth: .infinity) }
                    .buttonStyle(GhostButtonStyle(height: 28)).disabled(casting.runningElsewhere)
            case .paused(let reason):
                progress
                firstRunNote
                if let reason { Text(reason).font(.system(size: 12)).foregroundStyle(p.amber).fixedSize(horizontal: false, vertical: true) }
                HStack(spacing: 6) {
                    if endpoint.configured {
                        Button { Task { await model.resumeCasting() } } label: { Text("续跑").frame(maxWidth: .infinity) }
                            .buttonStyle(PrimaryButtonStyle(height: 28))
                    } else {
                        Button("去设置") { model.openSettings(.casting) }
                    }
                    Button { Task { await casting.cancel() } } label: { Text("放弃").frame(maxWidth: .infinity) }
                        .buttonStyle(GhostButtonStyle(height: 28)).help("清空这次选角的草稿")
                }
            case .review:
                if casting.review == nil {
                    HStack {
                        Button("重新加载审核") { Task { await casting.loadReview() } }
                        Button("放弃") { Task { await casting.cancel() } }
                    }
                } else if let m = casting.metrics {
                    CastingStatistics(metrics: m, casting: casting, duration: nil)
                }
            }
        }
        .task { await casting.refreshRedoChapters() }
    }

    /// 还没认识过全书人物时说明会多发哪些内容；续跑旧任务时也显示。
    @ViewBuilder private var firstRunNote: some View {
        if !casting.dossier.ready {
            Text(DossierStore.firstRunNote).font(.system(size: 11.5)).foregroundStyle(p.text3)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    @ViewBuilder private var progress: some View {
        ProgressBar(value: casting.fraction, tint: p.amber)
        HStack {
            Text(casting.total == 0 ? "准备中…" : "第 \(casting.done) / \(casting.total) 批")
            Spacer()
            if let left = casting.remaining { Text("预计还要 \(Format.duration(ms: UInt64(left.components.seconds) * 1000))") }
        }
        .font(.system(size: 11.5).monospacedDigit()).foregroundStyle(p.text3)
        if !casting.recent.isEmpty {
            VStack(alignment: .leading, spacing: 3) {
                ForEach(Array(casting.recent.enumerated()), id: \.offset) { _, line in
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        Text(ReviewNames.plain(line.speaker)).font(.system(size: 11.5, weight: .semibold)).foregroundStyle(p.text2)
                            .frame(width: 44, alignment: .leading).lineLimit(1)
                        Text(line.text).font(.system(size: 11.5)).foregroundStyle(p.text3).lineLimit(1)
                    }
                }
            }
            .padding(8)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(RoundedRectangle(cornerRadius: 8).fill(p.field))
        }
    }
}

// MARK: - 审核

private struct ReviewPanel: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let store: ProjectStore
    let casting: CastingStore
    let review: CastingReview
    @State private var showRerun = false
    @State private var reviewScene = false
    /// 用户没点过时，条数不多才默认展开。
    @State private var showMerges: Bool?
    private static let briefMerges = 12

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if let id = store.selectedChapterID, casting.canRerun(id) {
                Button("本章整段复核与试听") { reviewScene = true }
                    .sheet(isPresented: $reviewScene) { SceneAudition(casting: casting, chapter: id) }
            }
            if let id = store.selectedChapterID, casting.canRerun(id), model.settings.castingEndpoint.configured {
                Button("重选当前章…") { showRerun = true }
                    .confirmationDialog("重选当前章将丢弃本章尚未应用的纠正，受影响的后续批次可能重新请求。", isPresented: $showRerun) {
                        Button("确认重选", role: .destructive) { Task { await model.rerunCastingChapter() } }
                    }
            }
            if !casting.risks.isEmpty { RiskPanel(store: store, casting: casting) }
            if casting.previousSwap != nil {
                Button("撤销上次整段决定") { casting.undoSwap() }
            }
            ForEach(casting.added, id: \.name) { c in
                HStack(spacing: 6) {
                    Text(c.name).font(.system(size: 12.5, weight: .semibold))
                    Text("你新增的").font(.system(size: 10, weight: .bold)).foregroundStyle(p.accent)
                    Text("\(casting.addedLineCount(c.name)) 句").font(.system(size: 11).monospacedDigit()).foregroundStyle(p.text3)
                }
                .help("应用后建进角色列表并自动配声音；撤销全部指向它的纠正后自动去掉")
            }
            if !casting.sorted.shared.isEmpty {
                Toggle("同名称呼合用一个角色", isOn: Binding(get: { casting.sharesTitles },
                                                      set: { _ in casting.toggleSharedTitles() }))
                    .toggleStyle(.checkbox).font(.system(size: 12))
                    .help("例如各章的“少年”都用同一个角色和声音。不勾选时每场各算一个人")
            }
            if !review.mergeSuggestions.isEmpty {
                if let notice = casting.mergeNotice {
                    Text(notice).font(.system(size: 11.5)).foregroundStyle(p.amber).fixedSize(horizontal: false, vertical: true)
                }
                DisclosureGroup("合并建议 · \(review.mergeSuggestions.count) 条", isExpanded: Binding(
                    get: { showMerges ?? (review.mergeSuggestions.count <= Self.briefMerges) }, set: { showMerges = $0 })) {
                    LazyVStack(alignment: .leading, spacing: 8) { merges(review) }.padding(.top, 6)
                }
                .font(.system(size: 12)).foregroundStyle(p.text2)
            }
            if review.unknownLines > 0 {
                Text("\(review.unknownLines) 句未识别。未纠正的句子保留原说话人和表演。").font(.system(size: 11.5)).foregroundStyle(p.text3)
            }
            HStack(spacing: 6) {
                if casting.redoChapters.isEmpty {
                    Button {
                        casting.acceptAll()
                        Task { await model.applyCasting() }
                    } label: { Text("全部应用").frame(maxWidth: .infinity) }
                        .buttonStyle(PrimaryButtonStyle(height: 28))
                    Button { Task { await model.applyCasting() } } label: { Text("应用所选").frame(maxWidth: .infinity) }
                        .buttonStyle(GhostButtonStyle(height: 28))
                } else if model.settings.castingEndpoint.configured {
                    Button { Task { await model.resumeCasting() } } label: {
                        Text("补选这 \(casting.redoChapters.count) 章").frame(maxWidth: .infinity)
                    }
                    .buttonStyle(PrimaryButtonStyle(height: 28))
                    .help("保留其他章节的草稿，补选完成后再统一应用")
                } else {
                    Button("配置选角接口") { model.openSettings(.casting) }
                }
                Button { Task { await casting.cancel() } } label: { Text("放弃").frame(maxWidth: .infinity) }
                    .buttonStyle(GhostButtonStyle(height: 28))
            }
        }
        .disabled(casting.applying)
    }

    @ViewBuilder private func merges(_ review: CastingReview) -> some View {
        if casting.safeMerges.count < review.mergeSuggestions.count {
            Text("全部应用会跳过多目标、循环、影响人工纠正，以及可能是化名或证据不足的建议。要指定去向，请逐项选择后点“应用所选”。")
                .font(.system(size: 11.5)).foregroundStyle(p.amber)
        }
        let names = casting.reviewNames
        ForEach(review.mergeSuggestions, id: \.self) { m in
            Toggle(isOn: Binding(get: { casting.acceptedMerges.contains(m) }, set: { _ in casting.toggleMerge(m) })) {
                Text(names.merge(m)).font(.system(size: 12))
            }
            .toggleStyle(.checkbox)
            .disabled(casting.prohibited.contains(m) || casting.rejected.contains(m.from) || casting.rejected.contains(m.into)
                      || casting.corrections.values.contains(m.from))
            Button(casting.prohibited.contains(m) ? "允许合并" : "本次禁止合并") {
                casting.toggleProhibition(m)
            }.buttonStyle(.link).controlSize(.small)
        }
    }
}

/// 一次只展开一个引号单元，前后文只读。应用时整组纠正和锁定。
private struct RiskPanel: View {
    @Environment(\.palette) private var p
    let store: ProjectStore
    let casting: CastingStore
    @Environment(AppModel.self) private var model
    @State private var index = 0
    @State private var all = false
    @State private var wholeBook = false
    /// 正在整段对照的疑点。换章后疑点卡会换掉，窗口不能跟着关。
    @State private var comparing: CastingRisk?
    @State private var adding = false

    var body: some View {
        let chapter = store.selectedChapterID
        let within = { (list: [CastingRisk]) in wholeBook ? list : list.filter { $0.chapterId == chapter } }
        let recommended = within(casting.recommended), every = within(casting.risks)
        let list = all ? every : recommended
        VStack(alignment: .leading, spacing: 8) {
            Text("不看也可以直接应用，应用后在正文里点名字随时能改。").foregroundStyle(p.text3)
                .fixedSize(horizontal: false, vertical: true)
            Picker("", selection: $all) {
                Text("建议看 \(recommended.count)").tag(false)
                Text("全部 \(every.count)").tag(true)
            }
            .pickerStyle(.segmented).labelsHidden()
            .help("其余多是路人插话，或只露一两面的人")
            HStack {
                Toggle("显示全书的疑点", isOn: $wholeBook).toggleStyle(.checkbox)
                Spacer()
                if !wholeBook, let next = nextChapter {
                    Button("下一个要看的章") { Task { await casting.locate(next) } }.buttonStyle(.link)
                        .help(next.chapter)
                }
            }
            if list.isEmpty {
                Text(wholeBook ? "没有建议核对的疑点。" : "这一章没有要看的疑点。").foregroundStyle(p.text3)
            } else { card(list) }
        }
        .font(.system(size: 12)).controlSize(.small)
        .sheet(isPresented: Binding(get: { comparing != nil }, set: { if !$0 { comparing = nil } })) {
            if let risk = comparing {
                SceneAudition(casting: casting, chapter: risk.chapterId, focus: risk.segmentIds.first)
            }
        }
        .onChange(of: all) { index = 0 }
        .onChange(of: wholeBook) { index = 0 }
        .onChange(of: wholeBook ? nil : store.selectedChapterID) { index = 0 }
    }

    /// 当前章之后第一处建议看的疑点；后面没有了就从头找。
    private var nextChapter: CastingRisk? {
        let order = Dictionary(store.chapters.enumerated().map { ($1.id, $0) }, uniquingKeysWith: { a, _ in a })
        let here = store.selectedChapterID.flatMap { order[$0] } ?? -1
        let others = casting.recommended.compactMap { r in order[r.chapterId].map { (at: $0, risk: r) } }.filter { $0.at != here }
        return (others.filter { $0.at > here }.min { $0.at < $1.at } ?? others.min { $0.at < $1.at })?.risk
    }

    @ViewBuilder private func card(_ list: [CastingRisk]) -> some View {
        let count = list.count
        if count > 0 {
            let position = min(index, count - 1)
            let risk = list[position]
            let correction = risk.segmentIds.first.flatMap { casting.corrections[$0] }
            let shown = casting.reviewNames
            VStack(alignment: .leading, spacing: 6) {
                HStack {
                    Text("疑点 \(position + 1) / \(count)").bold()
                    Spacer()
                    Button("上一处") { index = position - 1 }.disabled(position == 0).keyboardShortcut(.upArrow, modifiers: [.command, .option])
                    Button("下一处") { index = position + 1 }.disabled(position + 1 == count).keyboardShortcut(.downArrow, modifiers: [.command, .option])
                }
                Text(risk.reason).foregroundStyle(p.amber)
                Button(risk.chapter) { Task { await casting.locate(risk) } }
                    .buttonStyle(.link).lineLimit(1).help("跳到原文")
                if !risk.before.isEmpty { Text(risk.before).foregroundStyle(p.text3).lineLimit(3) }
                Text(risk.text).fontWeight(.medium).textSelection(.enabled).lineLimit(6)
                if !risk.after.isEmpty { Text(risk.after).foregroundStyle(p.text3).lineLimit(3) }
                Text("原判断 · \(risk.speaker.map { shown($0) } ?? "未知")")
                HStack {
                    Button("整段对照") { comparing = risk }
                    if let original = risk.speaker, casting.isSpeaker(original), correction == nil {
                        Button("冻结原判断") { casting.correct(risk, to: original) }
                    }
                }
                HStack {
                    if let speaker = correction ?? risk.speaker { listen(speaker, risk) }
                    if let other = risk.suggestion, other != (correction ?? risk.speaker) { listen(other, risk) }
                }
                NamePickButton(title: correction.map { "应用后锁定 · \(shown($0))" } ?? "确认或改选说话人",
                               current: correction ?? risk.speaker, choices: casting.speakerChoices) { c in
                    casting.correct(risk, to: c.id)
                }
                HStack {
                    if correction != nil { Button("撤销纠正") { casting.correct(risk, to: nil) } }
                    Button("新增角色…") { adding = true }
                }
                if adding {
                    NewCharacterForm(casting: casting, risk: risk) { adding = false }.id(risk.segmentIds)
                }
                if let name = risk.suggestion, casting.isSpeaker(name), name != correction {
                    Button("按标签改为“\(shown(name))”") { casting.correct(risk, to: name) }
                }
            }
            .font(.system(size: 12)).controlSize(.small)
            .padding(8).background(RoundedRectangle(cornerRadius: 8).fill(p.field))
            .onChange(of: index) { adding = false }
        }
    }
    private func listen(_ name: String, _ risk: CastingRisk) -> some View {
        Button("听\(casting.reviewNames(name))") {
            let pair = [risk.speaker, risk.suggestion, name].compactMap { $0 }
            let voice = casting.auditionVoices(for: pair)[name] ?? casting.localVoice(for: name)
            casting.hear([name: voice])
            model.voicePreview.toggle(voiceID: voice, language: casting.store.summary.language,
                                      text: VoicePreview.auditionText(risk.text), key: "risk-\(name)-\(risk.segmentIds.first ?? 0)")
        }.lineLimit(1)
    }
}

private struct CastingStatistics: View {
    let metrics: CastingMetrics
    let casting: CastingStore
    let duration: Duration?

    var body: some View {
        let m = metrics
        DisclosureGroup("本次运行 · \(m.logicalCalls) 次调用") {
            VStack(alignment: .leading, spacing: 4) {
                Text("提取 \(m.rosterRequests) 次 · \(m.rosterMs) 毫秒")
                Text("判定 \(m.lineRequests) 次 · \(m.lineMs) 毫秒")
                Text("复核 \(m.reviewRequests) 次 · \(m.reviewMs) 毫秒")
                Text("命中缓存 · 提取 \(m.rosterHits) / 判定 \(m.lineHits)")
                Text("排队 \(m.queueMs) · 重试 \(m.retryMs) · 写库 \(m.writeMs) 毫秒")
                Text("HTTP \(m.httpRequests) 次 · 重试 \(m.httpRetries) · 降级 \(m.modeDowngrades + m.effortDowngrades)")
                Text("发送 \(m.requestChars) 字符 · 用量 \(m.totalTokens.map(String.init) ?? "未返回")")
                if m.usageMissing > 0 { Text("其中 \(m.usageMissing) 次用量缺失") }
                if !casting.batches.isEmpty {
                    DisclosureGroup("分批明细（\(casting.batches.count)）") {
                        LazyVStack(alignment: .leading, spacing: 6) {
                            ForEach(casting.batches.indices, id: \.self) { i in
                                let item = casting.batches[i]
                                let data = item.metrics
                                let title = casting.store.chapters.first { $0.id == item.chapterId }?.displayTitle ?? "章节"
                                Text("\(title) · 第 \(item.batchNo + 1) 批 · \(item.restored ? "恢复" : item.completed ? "完成" : "中断")")
                                Text("提取 \(data.rosterMs) / 判定 \(data.lineMs) / 写库 \(data.writeMs) 毫秒 · HTTP \(data.httpRequests)")
                                    .foregroundStyle(.secondary)
                            }
                        }
                    }
                }
                if let duration { Text("人工审核 \(duration.components.seconds) 秒") }
                if let ms = m.firstSceneAudibleMs { Text("到首场试听 \(Format.duration(ms: ms))") }
                if let ms = m.firstChapterAudibleMs { Text("到首章就绪 \(Format.duration(ms: ms))") }
            }.frame(maxWidth: .infinity, alignment: .leading)
        }.font(.system(size: 11.5).monospacedDigit())
    }
}
