// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

struct MixStudio: View {
    enum Page: String, CaseIterable {
        case sounds = "素材与建议", tracks = "混音时间线", dialogue = "场景对白", stems = "导出分轨"
    }
    struct Request: Identifiable {
        let id = UUID()
        let prompt: String
        let music: Bool
        let segment: Int64
    }

    let model: AppModel
    @Environment(\.dismiss) private var dismiss
    @State private var session: MixSession
    @State private var page = Page.sounds
    @State private var generation: Request?
    @State private var replacement: MixClip?
    @State private var confirmClose = false

    init(model: AppModel, store: ProjectStore, chapter: Int64) {
        self.model = model
        _session = State(initialValue: MixSession(store: store, chapter: chapter))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            header
            Divider()
            if let message = session.error ?? session.notice {
                HStack {
                    Label(message, systemImage: session.error == nil ? "checkmark.circle" : "exclamationmark.triangle")
                        .foregroundStyle(session.error == nil ? Color.secondary : .orange)
                    Spacer()
                    Button("关闭提示", systemImage: "xmark") { session.error = nil; session.notice = nil }
                        .labelStyle(.iconOnly).buttonStyle(.plain)
                }
            }
            pane.frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            Divider()
            HStack {
                Text(session.chapterInfo?.displayTitle ?? "当前章节")
                    .lineLimit(1).truncationMode(.middle)
                Text("· \(session.clips.count) 条音轨").foregroundStyle(.secondary)
                Spacer()
                if session.busy { ProgressView().controlSize(.small) }
                if let cancel = session.cancellation { Button("取消导出") { cancel.cancel() } }
                Button("完成") {
                    if session.drafts.isEmpty { dismiss() } else { confirmClose = true }
                }.keyboardShortcut(.cancelAction).disabled(session.busy)
            }
        }
        .padding(20)
        .frame(minWidth: 860, idealWidth: 1000, maxWidth: 1280, minHeight: 550, idealHeight: 690, maxHeight: 850)
        .interactiveDismissDisabled(session.busy || !session.drafts.isEmpty)
        .confirmationDialog("有 \(session.drafts.count) 条音轨的修改还没应用", isPresented: $confirmClose) {
            Button("应用并关闭") {
                Task {
                    await session.applyDrafts()
                    if session.error == nil { dismiss() }
                }
            }
            Button("放弃修改", role: .destructive) { session.discardDrafts(); dismiss() }
            Button("继续编辑", role: .cancel) {}
        }
        .alert("有音轨放不进分轨", isPresented: Binding(get: { session.pendingExport != nil },
                                               set: { if !$0 { session.pendingExport = nil } }),
               presenting: session.pendingExport) { pending in
            Button("仍然导出") { Task { await session.export(to: pending.url, accepting: true) } }
            Button("取消", role: .cancel) {}
        } message: { pending in
            Text(pending.issues.map(\.message).joined(separator: "\n") + "\n\n继续导出时，这些音轨不会出现在成品里。")
        }
        .task {
            model.player?.setMixEditing(true)
            session.refreshPlayer = { [weak player = model.player] in await player?.refreshMix() }
            await session.reload()
        }
        .onDisappear {
            session.cancellation?.cancel()
            model.player?.setMixEditing(false)
        }
        .sheet(item: $generation) { request in
            GenerationPane(model: model, prompt: request.prompt, music: request.music) { url, version, params in
                generation = nil
                Task { await archive(request, url, version, params) }
            }
        }
    }

    private var header: some View {
        HStack(spacing: 14) {
            Label("对白与混音", systemImage: "slider.horizontal.3").font(.title2.bold())
            Spacer()
            Picker("工具", selection: $page) {
                ForEach(Page.allCases, id: \.self) { Text($0.rawValue).tag($0) }
            }
            .labelsHidden().pickerStyle(.segmented).fixedSize().disabled(session.busy)
            .onChange(of: page) { _, next in
                if next != .sounds { replacement = nil }
                if next != .tracks { model.player?.pause() }
            }
        }
    }

    @ViewBuilder private var pane: some View {
        switch page {
        case .sounds:
            VStack(alignment: .leading, spacing: 10) {
                if let replacement {
                    HStack {
                        Text("选择替换「\(replacement.settings.name)」的素材")
                        Spacer()
                        Button("取消替换") { self.replacement = nil }
                    }
                } else {
                    MixLinePicker(label: "插入到", lines: session.lines, value: $session.anchor)
                }
                SoundLibraryPane(model: model, anchor: session.anchor) { asset, id, gain in
                    let saved = if let replacement, id == nil {
                        await session.replace(replacement, with: asset)
                    } else {
                        await session.insert(asset, at: id, gain: gain)
                    }
                    if saved != nil { page = .tracks }
                    return saved
                } onGenerate: { prompt, music, id in
                    generation = Request(prompt: prompt, music: music, segment: id)
                }
            }.disabled(session.busy || session.history == nil)
        case .tracks:
            MixTracks(session: session, model: model) { clip in
                replacement = clip
                page = .sounds
            }
        case .dialogue:
            DialoguePane(model: model)
        case .stems:
            VStack(alignment: .leading, spacing: 16) {
                Label("当前章 · 48 kHz 立体声 WAV", systemImage: "waveform").font(.title2.bold())
                Text("每个角色独立成轨，另含旁白、配乐、环境声和音效。所有音轨从第 0 帧开始，空白处补静音。")
                Text("32 位浮点文件保留句级增益、淡化和闪避。分轨相加得到母带处理前的混音。角色与文件的对应关系见 manifest.json。")
                Text("请先完成本章人声合成。要制作含母带处理的 M4B 或 M4A，请使用「导出有声书」。").foregroundStyle(.secondary)
                Button("导出本章分轨…") {
                    let panel = NSSavePanel()
                    panel.nameFieldStringValue = "第\((session.chapterInfo?.idx ?? 0) + 1)章分轨"
                    panel.message = "选择新目录的名称与位置，不会覆盖已有目录。"
                    if panel.runModal() == .OK, let target = panel.url {
                        Task { await session.export(to: target) }
                    }
                }.buttonStyle(.borderedProminent).disabled(session.busy)
            }.padding()
        }
    }

    private func archive(_ request: Request, _ url: URL, _ version: String, _ params: String) async {
        defer { try? FileManager.default.removeItem(at: url) }
        do {
            let options = try JSONSerialization.jsonObject(with: Data(params.utf8)) as? [String: Any]
            let prompt = options?["prompt"] as? String ?? request.prompt
            let seed = (options?["seed"] as? NSNumber)?.uint64Value
            let asset = try await SoundLibrary.shared.addGenerated(
                projectURL: session.store.url, fileURL: url, name: String(prompt.prefix(50)),
                kind: request.music ? "music" : "sfx", prompt: prompt, modelVersion: version,
                parameters: ["json": params], seed: seed, license: "本机生成，分享前请核对模型许可")
            await session.insert(asset, at: request.segment)
            page = .tracks
        } catch { session.error = CoreErrorText.message(error) }
    }
}

struct MixLinePicker: View {
    let label: String
    let lines: [SegmentInfo]
    @Binding var value: Int64?

    var body: some View {
        Picker(label, selection: $value) {
            if value == nil { Text("请选择句子").tag(nil as Int64?) }
            ForEach(lines, id: \.id) { line in
                Text("\(line.idx + 1)　\(String(line.textRaw.prefix(32)))").tag(Optional(line.id))
            }
        }
    }
}
