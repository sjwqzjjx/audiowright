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
            if casting.phase == .review, let review = casting.review {
                CollapsibleSection(title: "待审核", trailing: "\(review.characters.count) 个角色") {
                    ReviewPanel(store: store, casting: casting, review: review)
                }
            }
            CollapsibleSection(title: "角色", trailing: "\(store.characters.count)") { CharacterList(store: store) }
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

    var body: some View {
        @Bindable var casting = casting
        let endpoint = model.settings.castingEndpoint
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 6) {
                AWIcon("cloud-engine", size: 13).foregroundStyle(p.text3)
                Text(casting.isRunning || casting.phase != .idle ? casting.engineLabel : endpoint.label)
                    .font(.system(size: 12, weight: .medium)).lineLimit(1)
                Spacer()
            }
            switch casting.phase {
            case .idle:
                Text(store.narrationMode == .single
                     ? "现在是单人模式：全书一个声音、不带情绪。选角识别每句台词是谁说的，应用后本书切到多人模式。"
                     : "选角会识别台词的说话人与情绪，保留已锁定的分配。")
                    .font(.system(size: 12)).foregroundStyle(p.text2).fixedSize(horizontal: false, vertical: true)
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
                progress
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
                    Text("本次运行 · 角色表 \(m.rosterRequests) 次 / \(Format.duration(ms: m.rosterMs))\n台词判定 \(m.lineRequests) 次 / \(Format.duration(ms: m.lineMs))")
                        .font(.system(size: 11.5).monospacedDigit()).foregroundStyle(p.text2)
                        .help("逻辑请求，含格式重试。输入 \(m.inputChars) 字符，输出 \(m.outputChars) 字符。")
                }
            }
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

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if !casting.risks.isEmpty { RiskPanel(casting: casting) }
            ForEach(review.characters, id: \.name) { c in row(c) }
            if !review.mergeSuggestions.isEmpty {
                Text("合并建议").font(.system(size: 11.5, weight: .semibold)).foregroundStyle(p.text2).padding(.top, 4)
                if casting.safeMerges.count < review.mergeSuggestions.count {
                    Text("全部应用会跳过多目标、循环或影响人工纠正的建议。要指定去向，请逐项选择后点“应用所选”。")
                        .font(.system(size: 11.5)).foregroundStyle(p.amber)
                }
                ForEach(review.mergeSuggestions, id: \.self) { m in
                    Toggle(isOn: Binding(get: { casting.acceptedMerges.contains(m) }, set: { _ in casting.toggleMerge(m) })) {
                        Text("把“\(m.from)”并进“\(m.into)”").font(.system(size: 12))
                    }
                    .toggleStyle(.checkbox)
                    .disabled(casting.rejected.contains(m.from) || casting.rejected.contains(m.into)
                              || casting.corrections.values.contains(m.from))
                }
            }
            if review.unknownLines > 0 {
                Text("\(review.unknownLines) 句未识别。未纠正的句子保留原说话人和表演。").font(.system(size: 11.5)).foregroundStyle(p.text3)
            }
            HStack(spacing: 6) {
                Button {
                    casting.acceptAll()
                    Task { await model.applyCasting() }
                } label: { Text("全部应用").frame(maxWidth: .infinity) }
                    .buttonStyle(PrimaryButtonStyle(height: 28))
                Button { Task { await model.applyCasting() } } label: { Text("应用所选").frame(maxWidth: .infinity) }
                    .buttonStyle(GhostButtonStyle(height: 28))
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
                    Text(c.name).font(.system(size: 12.5, weight: .semibold)).strikethrough(!kept)
                    if isNew { Text("新").font(.system(size: 10, weight: .bold)).foregroundStyle(p.accent) }
                    Text("\(c.lineCount) 句").font(.system(size: 11).monospacedDigit()).foregroundStyle(p.text3)
                }
                Text([c.gender.label, c.age.label, c.description].filter { !$0.isEmpty }.joined(separator: " · "))
                    .font(.system(size: 11)).foregroundStyle(p.text3).lineLimit(2)
            }
            Spacer(minLength: 4)
            if let sample = c.sampleSegmentId {
                let voice = CharacterVoices.guess(gender: c.gender, age: c.age, language: store.summary.language)
                AuditionButton(isPlaying: model.voicePreview.playingID == "review-\(c.name)", size: 26,
                               help: "用 \(c.name) 的一句台词试听") {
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
    @State private var index = 0

    var body: some View {
        let count = casting.risks.count
        if count > 0 {
            let position = min(index, count - 1)
            let risk = casting.risks[position]
            let correction = risk.segmentIds.first.flatMap { casting.corrections[$0] }
            let names = casting.availableSpeakers
            VStack(alignment: .leading, spacing: 6) {
                HStack {
                    Text("疑点 \(position + 1) / \(count)").bold()
                    Spacer()
                    Button("上一处") { index = position - 1 }.disabled(position == 0)
                    Button("下一处") { index = position + 1 }.disabled(position + 1 == count)
                }
                Text(risk.reason).foregroundStyle(p.amber)
                Button(risk.chapter) { Task { await casting.locate(risk) } }
                    .buttonStyle(.link).lineLimit(1).help("跳到原文")
                if !risk.before.isEmpty { Text(risk.before).foregroundStyle(p.text3).lineLimit(3) }
                Text(risk.text).fontWeight(.medium).textSelection(.enabled).lineLimit(6)
                if !risk.after.isEmpty { Text(risk.after).foregroundStyle(p.text3).lineLimit(3) }
                Text("原判断 · \(risk.speaker ?? "未知")")
                Menu(correction.map { "应用后锁定 · \($0)" } ?? "确认或改选说话人") {
                    if correction != nil { Button("撤销纠正") { casting.correct(risk, to: nil) } }
                    ForEach(names, id: \.self) { name in
                        Button(name) { casting.correct(risk, to: name) }
                    }
                }
                .disabled(names.isEmpty && correction == nil)
                if names.isEmpty { Text("暂无可选角色，可在应用后手动指定。").foregroundStyle(p.text3) }
                if let name = risk.suggestion, names.contains(name), name != correction {
                    Button("按标签改为“\(name)”") { casting.correct(risk, to: name) }
                }
            }
            .font(.system(size: 12)).controlSize(.small)
            .padding(8).background(RoundedRectangle(cornerRadius: 8).fill(p.field))
        }
    }
}

// MARK: - 角色表

private struct CharacterList: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let store: ProjectStore

    var body: some View {
        if store.characters.isEmpty {
            Text("还没有角色。选角之后这里列出识别出的角色和他们的声音。").font(.system(size: 12)).foregroundStyle(p.text3)
                .fixedSize(horizontal: false, vertical: true)
        } else {
            VStack(alignment: .leading, spacing: 8) {
                ForEach(store.characters, id: \.id) { c in row(c) }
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
            HStack(spacing: 6) {
                DropdownField(title: c.isNarrator || c.voiceId != nil ? voice.name : "跟随旁白（\(voice.name)）",
                              ball: p.role(voice.colorIndex),
                              items: VoiceCatalog.choices(language: store.summary.language, localOnly: model.voicesLocalOnly),
                              label: { "\($0.name) · \($0.detail)" }) { v in
                    Task { await model.setCharacterVoice(c, to: v.id) }
                }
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

    /// 还没配声音的新角色：按性别、年龄挑一个本机声音试听。
    static func guess(gender: Gender, age: AgeGroup, language: String) -> String {
        let local = voiceCatalogFor(localOnly: true)
        let pool = local.filter { $0.languages.first == language }
        let list = pool.isEmpty ? local : pool
        return (list.first { $0.gender == gender && $0.age == age } ?? list.first { $0.gender == gender } ?? list.first)?.id
            ?? VoiceCatalog.defaultID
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
