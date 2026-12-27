// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import AWInference
import SwiftUI
import UniformTypeIdentifiers

struct VoiceCreationPane: View {
    @Bindable var studio: VoiceStudio
    private var draft: VoiceDraft { studio.draft }
    private var designing: Bool { studio.page == .design }

    var body: some View {
        @Bindable var form = draft
        Text(designing ? "用描述生成三个声音" : "从单人录音制作声音").font(.title3.bold())
        HStack {
            TextField("声音名称", text: $form.name)
            Picker("语言", selection: $form.language) {
                Text("中文").tag("zh")
                Text("英文").tag("en")
            }.fixedSize()
        }
        if designing { designer } else { capture }
        if draft.audio != nil, designing == (draft.selected != nil) {
            Divider()
            review
        }
    }

    private var designer: some View {
        @Bindable var form = draft
        return VStack(alignment: .leading, spacing: 10) {
            HStack {
                Menu("预设描述") {
                    ForEach(["老年男声，质朴、略带沙哑，缓慢讲述", "少年，轻快而充满好奇",
                             "反派，低沉、语速缓慢而克制", "播音腔，温和明亮，咬字清晰"], id: \.self) { prompt in
                        Button(prompt) { draft.prompt = prompt }
                    }
                }
                if let store = studio.model.project {
                    NamePickButton(title: "从角色生成描述", choices: { NameChoice.characters(store.characters) }) { c in
                        if let role = store.character(Int64(c.id)) { draft.fromCharacter(role) }
                    }
                }
            }
            TextField("描述年龄、音色、语速和语气", text: $form.prompt, axis: .vertical).lineLimit(3...6)
            Button("生成三个候选") {
                studio.run("加载声音设计模型…") {
                    if let reason = studio.preview.blockedReason?() { throw StudioFailure(reason) }
                    draft.clearReference()
                    try await draft.generate(client: studio.client) { studio.progress = $0 }
                }
            }.buttonStyle(.borderedProminent)
            ForEach(Array(draft.candidates.enumerated()), id: \.element.id) { i, sample in
                HStack {
                    Text("候选 \(i + 1)").bold()
                    Text(String(format: "%.1f 秒", Double(sample.pcm.count) / 96_000)).foregroundStyle(.secondary)
                    Spacer()
                    Button("试听") { studio.preview.listen(sample.pcm, key: sample.id.uuidString) }
                    Button(draft.selected?.id == sample.id ? "已选中" : "选作克隆参考音") { draft.choose(sample) }
                }
            }
        }
    }

    @ViewBuilder private var capture: some View {
        Text("建议使用 5–30 秒清晰独白。避免配乐、混响和多人对话。原文件会单独保存在本机。")
            .foregroundStyle(.secondary)
        HStack {
            Button("开始录音") { studio.record(.sample) }
            Button("导入音频或视频…") {
                guard let url = studio.pickFile([.audio, .movie]) else { return }
                studio.run("正在截取、清理和转写…", hold: true) {
                    try await draft.load(url, root: studio.root, recorded: false)
                }
            }
        }
        if let report = draft.report {
            Text("\(draft.source) · 从 \(Double(report.startFrame) / 48_000, specifier: "%.1f") 秒开始 · \(Double(report.pcm.count) / 96_000, specifier: "%.1f") 秒")
            Text(report.remarks.isEmpty ? "质量良好" : report.remarks.count > 1 ? "建议改善录音" : "质量一般").bold()
            ForEach(report.remarks, id: \.self) { Text($0).foregroundStyle(.secondary) }
            if report.filtered { Text("已使用 DeepFilterNet 降噪") }
            Divider()
            consent
        }
    }

    @ViewBuilder private var consent: some View {
        @Bindable var form = draft
        Text("使用同意").font(.headline)
        if draft.declaration != nil {
            Label("本次声明与随机数字匹配", systemImage: "checkmark.circle")
        } else {
            if draft.recordedHere {
                Text("本人录制请朗读「\(VoiceChallenge.statement)，\(draft.statement.suffix(6))」。数字逐个念。")
                Button("录制本人声明") { studio.record(.statement) }
            }
            Toggle("我已获得授权，按许可使用此声音", isOn: $form.authorized)
            if draft.authorized {
                TextField("授权人", text: $form.owner)
                TextField("授权范围与期限", text: $form.license)
                Button(draft.proof == nil ? "添加授权证明…" : "重新选择授权证明…") {
                    guard let url = studio.pickFile([.pdf, .image, .plainText, .audio]) else { return }
                    studio.run("读取证明…") {
                        draft.proof = try await Task.detached { try VoiceCapture.read(url, limit: 16 * 1_048_576) }.value
                    }
                }
            }
        }
    }

    @ViewBuilder private var review: some View {
        @Bindable var form = draft
        HStack {
            Text("复核文字稿").font(.headline)
            Spacer()
            Button("播放参考音") { if let audio = draft.audio { studio.preview.listen(audio, key: "reference") } }
        }
        TextField("按实际读音校对文字稿", text: $form.transcript, axis: .vertical).lineLimit(2...6)
        Toggle("已试听并核对文字稿", isOn: $form.reviewed)
        Text("保存后使用 Base 模型克隆。请对比试听，跨模型音色可能有差异。").foregroundStyle(.secondary)
        if !studio.records.isEmpty {
            Picker("保存方式", selection: $form.replacement) {
                Text("新声音").tag(String?.none)
                ForEach(latest) { voice in
                    Text("为「\(voice.name)」创建第 \(voice.revision + 1) 版").tag(Optional(voice.id))
                }
            }
        }
        HStack {
            ForEach(["zh", "en"], id: \.self) { lang in
                Button(lang == "zh" ? "中文试读" : "英文试读") {
                    studio.run("正在克隆试读…") {
                        if let reason = studio.preview.blockedReason?() { throw StudioFailure(reason) }
                        let data = try await draft.preview(client: studio.client, language: lang)
                        studio.preview.listen(data, key: "preview-" + lang)
                    }
                }
            }
            Spacer()
            Button("保存到声音库") { studio.save() }.buttonStyle(.borderedProminent)
                .disabled(draft.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
        }.disabled(!draft.reviewed || draft.consent == nil || draft.transcript.isEmpty)
    }

    private var latest: [VoiceRecord] {
        var used = Set<Substring>()
        return studio.records.filter { record in
            record.isUsable && used.insert(record.id.split(separator: ":")[1]).inserted
        }
    }
}
