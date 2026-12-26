// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 检查器 · 选角：任务卡（开始 / 暂停 / 续跑、进度、最近台词、引擎与预计用时）、
/// 待审核（新角色、合并建议，逐条取舍，“全部应用”）、角色表（换声音、用真实台词试听）。
struct CastingPanel: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let store: ProjectStore
    let casting: CastingStore

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            CollapsibleSection(title: "选角任务", trailing: phaseText) { JobCard(store: store, casting: casting) }
            if casting.dossier.ready {
                CollapsibleSection(title: "全书人物", trailing: "\(casting.dossier.people.count)") {
                    DossierPanel(store: store, casting: casting)
                }
            }
            if casting.phase == .review, let review = casting.review {
                CollapsibleSection(title: "待审核", trailing: "\(review.characters.count) 个角色") {
                    ReviewPanel(store: store, casting: casting, review: review)
                }
            }
            if VoiceCatalog.assignable(language: store.summary.language).isEmpty {
                Button("声音库里没有能自动分配的声音，去添加", systemImage: "waveform.badge.plus") { model.go(.voices) }
                    .buttonStyle(.link)
            }
            CollapsibleSection(title: "本书角色库", trailing: "\(store.characters.count)") { CharacterList(store: store) }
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
                        Text(line.speaker).font(.system(size: 11.5, weight: .semibold)).foregroundStyle(p.text2)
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
            if !casting.risks.isEmpty { RiskPanel(casting: casting) }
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
            ForEach(review.characters.filter { !TemporaryRoles.isTemporary($0) }, id: \.name) { c in row(c) }
            TemporaryRolesSection(casting: casting, characters: review.characters.filter(TemporaryRoles.isTemporary)) { row($0) }
            if !review.mergeSuggestions.isEmpty {
                Text("合并建议").font(.system(size: 11.5, weight: .semibold)).foregroundStyle(p.text2).padding(.top, 4)
                if let notice = casting.mergeNotice {
                    Text(notice).font(.system(size: 11.5)).foregroundStyle(p.amber).fixedSize(horizontal: false, vertical: true)
                }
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

    private func row(_ c: ReviewCharacter) -> some View {
        let isNew = c.existingId == nil
        let kept = !casting.rejected.contains(c.name)
        return HStack(alignment: .top, spacing: 8) {
            if isNew {
                Toggle("", isOn: Binding(get: { kept }, set: { _ in casting.toggleReject(c.name) }))
                    .toggleStyle(.checkbox).labelsHidden().help(kept ? "保留这个新角色" : "不要这个角色")
            }
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(c.displayName).font(.system(size: 12.5, weight: .semibold)).strikethrough(!kept)
                    if isNew { Text("新").font(.system(size: 10, weight: .bold)).foregroundStyle(p.accent) }
                    Text("\(c.lineCount) 句").font(.system(size: 11).monospacedDigit()).foregroundStyle(p.text3)
                }
                Text([c.gender.label, c.age.label, c.description].filter { !$0.isEmpty }.joined(separator: " · "))
                    .font(.system(size: 11)).foregroundStyle(p.text3).lineLimit(2)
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
    }
}

/// 一次只展开一个引号单元，前后文只读。应用时整组纠正和锁定。
private struct RiskPanel: View {
    @Environment(\.palette) private var p
    let casting: CastingStore
    @Environment(AppModel.self) private var model
    @State private var index = 0
    @State private var audition = false
    @State private var adding = false

    var body: some View {
        let count = casting.risks.count
        if count > 0 {
            let position = min(index, count - 1)
            let risk = casting.risks[position]
            let correction = risk.segmentIds.first.flatMap { casting.corrections[$0] }
            let names = casting.availableSpeakers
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
                    Button("整段对照") { audition = true }
                        .sheet(isPresented: $audition) {
                            SceneAudition(casting: casting, chapter: risk.chapterId, focus: risk.segmentIds.first)
                        }
                    if let original = risk.speaker, names.contains(original), correction == nil {
                        Button("冻结原判断") { casting.correct(risk, to: original) }
                    }
                }
                HStack {
                    if let speaker = correction ?? risk.speaker { listen(speaker, risk) }
                    if let other = risk.suggestion, other != (correction ?? risk.speaker) { listen(other, risk) }
                }
                Menu(correction.map { "应用后锁定 · \(shown($0))" } ?? "确认或改选说话人") {
                    if correction != nil { Button("撤销纠正") { casting.correct(risk, to: nil) } }
                    ForEach(names, id: \.self) { name in
                        Button(shown(name)) { casting.correct(risk, to: name) }
                    }
                    Divider()
                    Button("新增角色…") { adding = true }
                }
                if adding {
                    NewCharacterForm(casting: casting, risk: risk) { adding = false }.id(risk.segmentIds)
                }
                if let name = risk.suggestion, names.contains(name), name != correction {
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

// MARK: - 角色表

private struct CharacterList: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let store: ProjectStore
    @State private var renaming: Int64?

    var body: some View {
        if store.characters.isEmpty {
            Text("还没有角色。选角之后这里列出识别出的角色和他们的声音。").font(.system(size: 12)).foregroundStyle(p.text3)
                .fixedSize(horizontal: false, vertical: true)
        } else {
            let groups = TemporaryRoles.grouped(store.characters)
            VStack(alignment: .leading, spacing: 8) {
                ForEach(groups.single, id: \.id) { c in row(c) }
                ForEach(groups.shared, id: \.name) { group in
                    DisclosureGroup("\(group.name) · \(group.members.count) 个同名角色") {
                        LazyVStack(alignment: .leading, spacing: 8) {
                            ForEach(group.members, id: \.id) { c in row(c) }
                        }
                        .padding(.top, 6)
                    }
                    .font(.system(size: 12.5))
                }
            }
        }
    }

    /// “女 · 青年”；都不知道时 nil。
    static func traits(_ c: CharacterInfo) -> String? {
        let parts = [c.gender.label, c.age.label].filter { !$0.isEmpty }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }

    private func row(_ c: CharacterInfo) -> some View {
        let voice = VoiceCatalog.option(c.shownVoiceID(book: store.voiceID))
        let key = "char-\(c.id)"
        return VStack(alignment: .leading, spacing: 5) {
            HStack(spacing: 6) {
                VoiceBall(color: p.role(store.colorIndex(of: c.id)), size: 12)
                Text(c.name).font(.system(size: 12.5, weight: .semibold))
                if !c.isNarrator {
                    Button { renaming = renaming == c.id ? nil : c.id } label: {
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
                    Text("\(c.lineCount) 句").font(.system(size: 11).monospacedDigit()).foregroundStyle(p.text3)
                }
                Spacer()
                if !c.isNarrator, let confidence = c.avgConfidence {
                    Text("置信 \(Int((confidence * 100).rounded()))%").font(.system(size: 11).monospacedDigit())
                        .foregroundStyle(confidence < 0.6 ? p.amber : p.text3)
                        .help("AI 判给这个角色的台词的平均把握；偏低时建议逐句检查说话人")
                }
            }
            if renaming == c.id {
                if let reason = model.renameBlockedReason {
                    Text(reason).font(.system(size: 11)).foregroundStyle(p.amber)
                        .fixedSize(horizontal: false, vertical: true)
                } else {
                    RenameCharacterForm(character: c) { renaming = nil }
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
