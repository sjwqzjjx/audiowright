// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

struct SoundSuggestionsPane: View {
    let store: ProjectStore
    let anchor: Int64?
    let assets: [SoundAsset]
    let playing: String?
    let listen: (SoundChoice) -> Void
    let onInsert: SoundInsert
    let onGenerate: (String, Bool, Int64) -> Void

    @State private var scope = SoundAnalysis.Scope.sentence
    @State private var request: SoundAnalysis?
    @State private var showExcluded = false
    @State private var attempt = 0
    @State private var model: SoundReviewModel

    init(store: ProjectStore, anchor: Int64?, assets: [SoundAsset], playing: String?,
         listen: @escaping (SoundChoice) -> Void, onInsert: @escaping SoundInsert,
         onGenerate: @escaping (String, Bool, Int64) -> Void) {
        self.store = store
        self.anchor = anchor
        self.assets = assets
        self.playing = playing
        self.listen = listen
        self.onInsert = onInsert
        self.onGenerate = onGenerate
        _model = State(initialValue: SoundReviewModel(project: store.project, url: store.url, chapter: store.selectedChapterID))
    }

    private var review: SoundReview { model.review }
    private var busy: Bool { model.busy }

    private var visible: [SoundSuggestion] {
        review.items.filter { showExcluded || ($0.occurred && $0.state != .rejected && $0.state != .muted) }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Picker("分析范围", selection: $scope) {
                ForEach(SoundAnalysis.Scope.allCases, id: \.self) { item in Text(item.rawValue).tag(item) }
            }
            Button(busy ? "处理中…" : "确认分析范围…", action: confirm)
                .disabled(!model.canChange || store.selectedChapter == nil || (scope != .chapter && anchor == nil))
            Text("仅在本机分析。建议以虚线标示，采纳前不会生成。")
                .font(.caption).foregroundStyle(.secondary)
            if let failure = model.failure { Text(failure).foregroundStyle(.red) }
            if !model.loaded {
                if model.failure == nil { Text("正在读取本章审核记录…").foregroundStyle(.secondary) }
                else { Button("重新读取审核记录") { attempt += 1 } }
            }
            Toggle("显示排除、已拒绝和静音项", isOn: $showExcluded).toggleStyle(.checkbox)
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 10) {
                    if visible.isEmpty && !busy { Text("暂无可用建议").foregroundStyle(.secondary) }
                    ForEach(visible) { item in
                        SoundSuggestionRow(item: item, assets: assets, fetching: model.fetching == item.id, playing: playing,
                                           listen: listen, update: { item, action in
                                               Task { await model.update(item, action: action, insert: onInsert, generate: onGenerate) }
                                           })
                            .id(item)
                    }
                    if !review.items.isEmpty { statistics }
                }
            }
        }
        .disabled(busy)
        .task(id: attempt) { await model.load() }
        .onDisappear { model.active = false }
        .alert("允许本次音效分析？", isPresented: Binding(
            get: { request != nil }, set: { if !$0 { request = nil } }
        ), presenting: request) { plan in
            Button("仅分析此次范围") { Task { await model.analyze(plan) } }
            Button("取消", role: .cancel) {}
        } message: { plan in
            Text("《\(plan.title)》· \(plan.scope.rawValue)。本机读取所选范围，原文证据和审核记录保存在本项目，不随分享副本发送。")
        }
    }

    private var statistics: some View {
        DisclosureGroup("本章审核统计") {
            VStack(alignment: .leading, spacing: 4) {
                Text("每十分钟手删 \(review.deletionsPerTenMinutes, specifier: "%.1f") 次 · 重复 \(review.repeats) 次")
                Text("对白遮蔽 \(review.items.filter(\.masksDialogue).count) 处")
                if let ms = review.meanErrorMS { Text("平均定位偏差 \(ms, specifier: "%.0f") 毫秒") }
                else { Text("尚未标注定位偏差") }
                Text("按已分析范围估算时长。手删按混音时间线自动统计，遮蔽和定位偏差由试听者标注，重复按同一段音频计算。")
                    .foregroundStyle(.secondary)
            }.font(.caption)
        }
    }

    private func confirm() {
        guard let chapter = store.selectedChapter else { return }
        do {
            if scope == .scene, try store.project.scenes(chapterId: chapter.id).allSatisfy({ $0.start == nil }) {
                model.failure = "本章还没有场景标记，请先标记场景或改用选句。"
                return
            }
            request = SoundAnalysis(chapterID: chapter.id, title: chapter.displayTitle, scope: scope,
                                    selected: anchor, revision: try store.project.editStatus().revision,
                                    estimatedSeconds: Double(chapter.estDurationMs) / 1000)
        } catch { model.failure = error.localizedDescription }
    }
}

enum SoundReviewAction {
    case save, insert(SoundChoice), generate
}

private struct SoundSuggestionRow: View {
    @State var item: SoundSuggestion
    let assets: [SoundAsset]
    let fetching: Bool
    let playing: String?
    let listen: (SoundChoice) -> Void
    let update: (SoundSuggestion, SoundReviewAction) -> Void

    private var match: SoundChoice? { item.choice(in: assets) }

    /// 同一事件的内置素材，去掉项目里已有且能用的。
    private var library: [BuiltinSound] {
        let own = Set(assets.filter(\.isUsable).map(\.id))
        return BuiltinSounds.shared.matches(event: item.event, kind: item.kind).filter { !own.contains($0.assetID) }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text(item.event).bold()
                Spacer()
                Text(item.occurred ? item.state.rawValue : "已排除").foregroundStyle(.secondary)
            }
            Text("\(item.subject) · \(item.tense) · \(item.occurred ? "已发生" : "未确认发生")").font(.caption)
            Text(item.evidence).font(.callout).lineLimit(4).textSelection(.enabled)
            if item.occurred {
                TextField("声音描述", text: $item.prompt, axis: .vertical)
                Picker("匹配", selection: $item.preferredID) {
                    Text("自动匹配").tag(String?.none)
                    Section("项目素材") {
                        ForEach(assets.filter { $0.isUsable && $0.kind == item.kind }) { asset in
                            Text(asset.name).tag(Optional(asset.id))
                        }
                    }
                    Section("内置素材") {
                        ForEach(library) { sound in Text(sound.name).tag(Optional(sound.assetID)) }
                    }
                }
                if let match {
                    Button(playing == match.id ? "停止试听" : "试听「\(match.name)」") { listen(match) }
                } else {
                    Text("库中暂无匹配素材").foregroundStyle(.secondary)
                }
                HStack {
                    if item.state != .accepted {
                        Button("采纳") { item.state = .accepted; item.reason = ""; update(item, .save) }
                    } else if item.trackID != nil {
                        Label("已插入", systemImage: "checkmark").foregroundStyle(.secondary)
                            .help("在混音时间线移除这条音轨后可以再次插入")
                    } else if let match {
                        Button(fetching ? "正在下载…" : "插入原句") { update(item, .insert(match)) }
                    }
                    if item.trackID == nil, item.canGenerate(in: assets) {
                        Button("选择生成…") { update(item, .generate) }
                    }
                    Button(item.state == .muted ? "恢复" : "静音") {
                        item.state = item.state == .muted ? .pending : .muted
                        update(item, .save)
                    }
                }
                HStack {
                    TextField("拒绝原因", text: $item.reason)
                    Button("拒绝") { item.state = .rejected; update(item, .save) }
                        .disabled(item.reason.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
                if item.trackID == nil {
                    LabeledContent("插入音量") {
                        HStack {
                            Slider(value: $item.intensity, in: SoundSuggestion.intensities)
                            Text("\(item.gainOffset, format: .number.precision(.fractionLength(0)).sign(strategy: .always())) dB")
                                .monospacedDigit().frame(width: 52, alignment: .trailing)
                        }
                    }.help("相对这类素材的默认音量，插入时生效")
                }
                DisclosureGroup("试听反馈") {
                    Toggle("遮蔽对白", isOn: $item.masksDialogue)
                    TextField("定位偏差（毫秒）", value: $item.errorMS, format: .number)
                }
                Button("保存调整") { update(item, .save) }
            }
        }
        .padding(10)
        .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(.secondary.opacity(0.5),
                                                                style: StrokeStyle(lineWidth: 1, dash: [5, 4])))
    }
}
