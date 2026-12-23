// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 导出面板右侧表单：格式、拆分、范围、提示、响度、音质、字幕、元数据、输出位置。
struct ExportForm: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    @Bindable var exporter: ExportController

    private var store: ProjectStore { exporter.store }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            if let notice = exporter.notice {
                banner(color: p.text3, icon: "status-pending", text: notice) { EmptyView() }
            }
            LabeledField(label: "格式") {
                Chip(title: exporter.split == .perChapter ? "M4A（每章一个）" : "M4B 有声书（含章节）", icon: "m4b-document")
            }
            HStack(alignment: .top, spacing: 16) {
                LabeledField(label: "拆分") {
                    SegmentPicker(options: exporter.splits, selection: $exporter.split, label: \.title)
                }
                if exporter.hasVolumes {
                    LabeledField(label: "范围") { VolumeRangePicker(exporter: exporter) }
                }
            }
            splitNote
            if exporter.hasMix {
                LabeledField(label: "成品") {
                    SegmentPicker(options: ExportVersionChoice.allCases, selection: $exporter.version, label: \.title)
                }
                Text("混音含配乐、环境声和音效。标准响度以人声为准，加配乐不改变人声大小；ACX 和播客按整份成品分别测量。两版章标一致。")
                    .font(.system(size: 11.5)).foregroundStyle(p.text3)
                    .fixedSize(horizontal: false, vertical: true)
            }
            warnings
            LoudnessField(exporter: exporter)
            HStack(alignment: .top, spacing: 16) {
                LabeledField(label: "采样率") {
                    SegmentPicker(options: ExportController.sampleRates, selection: $exporter.settings.sampleRate,
                                  label: \.title)
                }
                LabeledField(label: "声道") {
                    SegmentPicker(options: ExportController.channelChoices, selection: $exporter.settings.channels,
                                  label: \.title)
                }
            }
            Text(formatNote).font(.system(size: 11.5)).foregroundStyle(p.text3)
                .fixedSize(horizontal: false, vertical: true)
            HStack(alignment: .top, spacing: 16) {
                LabeledField(label: "音质") {
                    MenuField(title: "\(exporter.bitrate) kbps", options: exporter.bitrates.map { "\($0) kbps" }) {
                        exporter.bitrate = UInt32($0.split(separator: " ").first ?? "64") ?? exporter.bitrate
                    }
                    .frame(width: 150)
                }
                LabeledField(label: "附加") {
                    Toggle(isOn: $exporter.srt) {
                        HStack(spacing: 5) { AWIcon("subtitles", size: 13); Text("同时导出 SRT 字幕") }
                    }
                    .toggleStyle(.checkbox).font(.system(size: 12.5)).frame(height: 32)
                }
            }
            MetadataFields(exporter: exporter)
            LabeledField(label: "输出位置") {
                PathRow(path: exporter.directory.path) { url in
                    exporter.directory = url
                    model.settings.exportDirectory = url
                }
            }
        }
        .task(id: exporter.rangeChapters.map(\.id)) { await exporter.refreshMixAvailability() }
    }

    /// 说明素材与成品的采样率可以不同。
    private var formatNote: String {
        let rate = "保留素材原始采样率，不同采样率的章节可合并导出为 \(exporter.settings.sampleRate.title)。"
        let channels = exporter.hasMix && exporter.settings.channels == .mono && exporter.version != .voice
            ? "单声道会合并左右声道，选立体声可保留声像。"
            : ExportController.channelNote(channels: exporter.settings.channels, loudness: exporter.settings.loudness)
        let top = exporter.bitrates.max().map { "，此格式最高 \($0) kbps" } ?? ""
        return rate + channels + "音质选项按编码器实际支持的码率列出\(top)。"
    }

    private var splitNote: some View {
        let title = store.summary.title
        let text: String = switch exporter.split {
        case .perVolume: "每卷一个 M4B，文件名“\(title) - 卷名.m4b”，章节标记为卷内各章。"
        case .wholeBook: exporter.hasVolumes ? "一个 M4B，章节标题写成“卷名 · 章名”。"
            : "一个 M4B，内含 \(exporter.chapterCount) 个章节标记。"
        case .perChapter: "每章一个 M4A 文件（按章序编号），适合逐章上传的平台。"
        }
        return Text(text).font(.system(size: 11.5)).foregroundStyle(p.text3).fixedSize(horizontal: false, vertical: true)
    }

    @ViewBuilder private var warnings: some View {
        if exporter.exceedsChapterLimit {
            banner(color: p.red, icon: "status-failed",
                   text: "单个文件超过 M4B 章节标记上限 \(ExportController.chapterLimit) 章（共 \(exporter.chapterCount) 章）。请改用“\(exporter.suggestedSplit.title)”，或缩小范围。") {
                Button("改用\(exporter.suggestedSplit.title)") { exporter.split = exporter.suggestedSplit }
                    .buttonStyle(GhostButtonStyle(height: 26))
            }
        } else if exporter.chapterCount == 0 {
            banner(color: p.amber, icon: "status-needs-review", text: exporter.startHint ?? "") { EmptyView() }
        } else if exporter.split == .wholeBook && exporter.estimatedMs > 100 * 3_600_000 {
            banner(color: p.amber, icon: "status-needs-review",
                   text: "单个文件\(Format.duration(ms: exporter.estimatedMs))，部分播放器打开会很慢。") { EmptyView() }
        }
        if unready > 0 {
            banner(color: p.amber, icon: "status-rendering",
                   text: "所选范围里还有 \(unready) 句没合成好，现在导出会报错。可以先合成：") {
                Button("排队合成") { Task { await model.renderExportRange() } }
                    .buttonStyle(GhostButtonStyle(height: 26)).disabled(model.renderer == nil)
            }
        }
    }

    /// 范围内未就绪的句数（按各章进度）。
    private var unready: Int {
        exporter.rangeChapters.reduce(0) { sum, c in
            guard let s = store.chapterStatus[c.id] else { return sum + Int(c.segmentCount) }
            return sum + Int(s.total) - Int(s.ready)
        }
    }

    private func banner<Action: View>(color: Color, icon: String, text: String,
                                      @ViewBuilder action: () -> Action) -> some View {
        HStack(spacing: 10) {
            AWIcon(icon, size: 15).foregroundStyle(color)
            Text(text).font(.system(size: 12)).fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 6)
            action()
        }
        .padding(10)
        .background(RoundedRectangle(cornerRadius: 9).fill(color.opacity(0.1)))
        .overlay(RoundedRectangle(cornerRadius: 9).strokeBorder(color.opacity(0.3)))
    }
}

/// 范围：勾选要导出的卷（全部 / 清空 / 逐卷勾选）。
struct VolumeRangePicker: View {
    @Environment(\.palette) private var p
    @Bindable var exporter: ExportController
    @State private var showList = false

    private var volumes: [VolumeInfo] { exporter.store.volumes }

    private var title: String {
        if exporter.allVolumesSelected { return "全部 \(volumes.count) 卷" }
        if exporter.selectedVolumes.isEmpty { return "未选择" }
        return "\(exporter.selectedVolumes.count) 卷"
    }

    var body: some View {
        Button { showList = true } label: {
            HStack(spacing: 8) {
                Text(title).font(.system(size: 13, weight: .medium))
                Spacer(minLength: 4)
                Image(systemName: "chevron.up.chevron.down").font(.system(size: 9, weight: .semibold)).foregroundStyle(p.text3)
            }
            .padding(.horizontal, 10).frame(width: 150, height: 32)
            .background(RoundedRectangle(cornerRadius: 8).fill(p.field.opacity(0.7)))
            .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(p.line))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .help("只导出其中几卷")
        .popover(isPresented: $showList, arrowEdge: .bottom) { list }
    }

    private var list: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 10) {
                Button("全部") { exporter.selectedVolumes = Set(volumes.map(\.id)) }
                Button("清空") { exporter.selectedVolumes = [] }
            }
            .buttonStyle(.link)
            ScrollView {
                VStack(alignment: .leading, spacing: 4) {
                    ForEach(volumes, id: \.id) { v in
                        Toggle(isOn: binding(v.id)) {
                            Text("\(v.title) · \(v.chapterCount) 章").font(.system(size: 12.5))
                        }
                        .toggleStyle(.checkbox)
                    }
                }
            }
            .frame(width: 260, height: min(300, CGFloat(volumes.count) * 24 + 8))
        }
        .padding(12)
    }

    private func binding(_ id: Int64) -> Binding<Bool> {
        Binding(get: { exporter.selectedVolumes.contains(id) },
                set: { on in
                    exporter.selectedVolumes = on ? exporter.selectedVolumes.union([id]) : exporter.selectedVolumes.subtracting([id])
                })
    }
}
