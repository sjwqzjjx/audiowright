// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 右侧检查器：基本设置（书名、模型档位、旁白声音、导出格式与导出入口）、当前句、渲染概况。
struct InspectorView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let store: ProjectStore

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Text("设置").font(.system(size: 12.5, weight: .semibold))
                    .frame(height: 40)
                    .overlay(alignment: .bottom) { Rectangle().fill(p.text).frame(height: 2) }
                Spacer()
            }
            .padding(.horizontal, 14)
            Hairline()
            ScrollView {
                VStack(alignment: .leading, spacing: 4) {
                    basics
                    CollapsibleSection(title: "当前句") { InspectorCurrentSentence(store: store) }
                    CollapsibleSection(title: "渲染", trailing: Format.percent(store.bookFraction)) { queueSummary }
                }
                .padding(.horizontal, 12).padding(.bottom, 16)
            }
        }
        .background(RoundedRectangle(cornerRadius: Metrics.cardRadius, style: .continuous).fill(p.panel))
        .overlay(RoundedRectangle(cornerRadius: Metrics.cardRadius, style: .continuous).strokeBorder(p.line))
        .padding(.bottom, 2)
    }

    private var profile: RenderProfile { model.renderer?.profile ?? model.settings.renderProfile }

    private var basics: some View {
        CollapsibleSection(title: "基本设置", trailing: "本机") {
            VStack(alignment: .leading, spacing: 14) {
                InspectorField(label: "标题") { ReadOnlyField(title: store.summary.title) }
                InspectorField(label: "模型") {
                    ReadOnlyField(title: "\(profile.modelName) · 本机", detail: "\(profile.lanes) 条通道并行合成 · 在设置里调整")
                        .onTapGesture { model.openSettings(.models) }
                        .help("在“设置 › 模型”里调整内存上限和通道数")
                }
                InspectorField(label: "旁白声音") {
                    let voice = VoiceCatalog.option(store.voiceID)
                    HStack(spacing: 8) {
                        DropdownField(title: voice.name, ball: p.role(voice.colorIndex),
                                      items: VoiceCatalog.ordered(for: store.summary.language),
                                      label: { "\($0.name) · \($0.detail)" }) { v in
                            Task { await model.setVoice(v.id) }
                        }
                        AuditionButton(isPlaying: model.voicePreview.playingID == voice.id, size: 30, help: "试听 \(voice.name)") {
                            model.voicePreview.toggle(voiceID: voice.id, language: store.summary.language)
                        }
                    }
                }
                InspectorField(label: "导出格式") {
                    HStack(spacing: 8) {
                        ReadOnlyField(title: "M4B（含章节）", detail: "每章导出时为 M4A")
                        Button("导出…") { model.showExport() }.buttonStyle(GhostButtonStyle(height: 30))
                            .help("打开导出面板（⌘E）")
                    }
                }
            }
        }
    }

    private var queueSummary: some View {
        VStack(alignment: .leading, spacing: 9) {
            ProgressBar(value: store.bookFraction, tint: p.amber)
            Text(RenderText.line(model.renderer, store: store)).font(.system(size: 12)).foregroundStyle(p.text2)
                .fixedSize(horizontal: false, vertical: true)
            Button { model.showQueue.toggle() } label: {
                Text(model.showQueue ? "收起队列面板" : "打开队列面板").frame(maxWidth: .infinity)
            }
            .buttonStyle(GhostButtonStyle(height: 28))
        }
    }
}

/// “当前句”分区：状态、原文 / 朗读文本、重合成 / 编辑。
private struct InspectorCurrentSentence: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let store: ProjectStore

    var body: some View {
        if let s = store.selectedSegmentID.flatMap(store.segment) {
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 6) {
                    Text("第 \(s.idx + 1) 句").foregroundStyle(p.text2)
                    Text("·").foregroundStyle(p.text3)
                    Text(s.kind.label).foregroundStyle(s.kind.roleIndex.map { p.role($0) } ?? p.text3)
                    Spacer()
                    SegmentStatusIcon(status: s.status)
                }
                .font(.system(size: 12))
                Text(s.textRaw).font(.system(size: 14, weight: .medium)).fixedSize(horizontal: false, vertical: true)
                if s.textSpoken != s.textRaw {
                    Text("朗读：\(s.textSpoken)").font(.system(size: 12)).foregroundStyle(p.text3)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if s.status == .failed {
                    Text(CoreErrorText.failureReason(store.failureReasons[s.id])).font(.system(size: 12)).foregroundStyle(p.red)
                }
                HStack(spacing: 6) {
                    action("rerender", "重合成") { Task { await model.renderer?.regenerate(s.id) } }
                        .disabled(model.renderer == nil)
                    action("edit-sentence", "编辑") { store.editingSegmentID = s.id }.disabled(s.kind == .pause)
                }
            }
        } else {
            Text("在句子列表里单击一句，这里显示它的详情。").font(.system(size: 12)).foregroundStyle(p.text3)
        }
    }

    private func action(_ icon: String, _ title: String, perform: @escaping () -> Void) -> some View {
        Button(action: perform) {
            HStack(spacing: 4) { AWIcon(icon, size: 13); Text(title).lineLimit(1).fixedSize() }.frame(maxWidth: .infinity)
        }
        .buttonStyle(GhostButtonStyle(height: 28, hPadding: 6))
    }
}
