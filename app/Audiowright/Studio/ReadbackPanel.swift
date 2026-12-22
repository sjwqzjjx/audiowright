// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AVFoundation
import AWCore
import AWInference
import SwiftUI
import UniformTypeIdentifiers

/// 回听列表的加载键：只用打开时快照的句子 ID 和显式刷新。渲染事件改写句子状态时不能变，
/// 否则正在进行的检查和试听会被反复取消。
struct ReadbackSource: Equatable {
    let project: ObjectIdentifier
    let segmentIDs: [Int64]
    let refresh: UUID
    let properNames: [String]
}

/// 仅检查传入范围里已生成的音频。默认以最终 textSpoken 为准，显式点击后才加载模型。
struct ReadbackPanel: View {
    let project: Project
    /// 打开时快照的句子 ID（按顺序）。
    let segmentIDs: [Int64]
    let properNames: [String]
    /// 低内存档回听期间暂停渲染；nil = 不暂停。
    let renderHold: ReadbackRenderHold?
    /// 试听前停掉章节播放，避免两路同时出声。
    let onAudition: (() -> Void)?
    let onSelect: ((Int64) -> Void)?

    @Environment(\.dismiss) private var dismiss
    @State private var review = ReadbackController()
    @State private var lines: [ReadbackLine] = []
    @State private var loading = true
    @State private var notice: String?
    @State private var refresh = UUID()
    @State private var player: AVAudioPlayer?
    @State private var playing: Int64?
    @State private var playback: Task<Void, Never>?
    @State private var onlyIssues = false
    @State private var exporting = false
    @State private var baseline: ReadbackDocument?
    @State private var names: [String] = []

    init(project: Project, segmentIDs: [Int64], properNames: [String] = [], renderHold: ReadbackRenderHold? = nil,
         onAudition: (() -> Void)? = nil, onSelect: ((Int64) -> Void)? = nil) {
        self.project = project
        self.segmentIDs = segmentIDs
        self.properNames = properNames
        self.renderHold = renderHold
        self.onAudition = onAudition
        self.onSelect = onSelect
    }

    var body: some View {
        let flagged = lines.filter(review.needsReview)
        let checked = lines.filter { review.comparisons[$0] != nil }.count
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("逐句回听").font(.title2.bold())
                Spacer()
                if review.running {
                    ProgressView().controlSize(.small)
                    Text(review.progress).monospacedDigit()
                    Button("取消检查") { review.cancel() }
                } else {
                    Button("刷新", systemImage: "arrow.clockwise") { refresh = UUID() }
                        .disabled(loading)
                    Button("检查全部（\(lines.count)）") {
                        review.check(lines, project: project, properNames: names, hold: renderHold)
                    }
                    .buttonStyle(.borderedProminent)
                    .disabled(lines.isEmpty || loading)
                }
            }
            Text("仅在本机识别已加载的成品音频。识别可能有误，请试听后判断。保留标记仅本次有效，原音频不变。")
                .font(.callout).foregroundStyle(.secondary)
            HStack {
                Text("已检查 \(checked) / \(lines.count) 句 · 待复核 \(flagged.count) 句").monospacedDigit()
                Spacer()
                Toggle("只看待复核", isOn: $onlyIssues).toggleStyle(.checkbox)
            }
            if review.pausesRendering {
                Label(ReadbackMemoryPolicy.notice, systemImage: "pause.circle").foregroundStyle(.secondary)
            }
            if let message = notice ?? review.error {
                Label(message, systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
            }
            if loading {
                ProgressView("正在读取音频…").frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if lines.isEmpty || (onlyIssues && flagged.isEmpty) {
                ContentUnavailableView(lines.isEmpty ? "暂无可回听的音频" : "没有待复核的句子",
                                       systemImage: "waveform",
                                       description: Text(lines.isEmpty ? "请先生成句子音频，再刷新列表。" : "取消筛选可查看其余句子。"))
            } else {
                List(onlyIssues ? flagged : review.ordered(lines)) { line in
                    row(line).padding(.vertical, 8)
                }
                .listStyle(.inset)
            }
            HStack {
                Spacer()
                Button("导出逐句基线…") {
                    baseline = ReadbackDocument(rows: review.baseline(lines))
                    exporting = true
                }
                .disabled(checked == 0 || loading || review.running)
                .help("保存本次已检查的朗读稿、识别稿、差异和保留标记到本地 JSON 文件")
                Button("完成") { dismiss() }.keyboardShortcut(.cancelAction)
            }
        }
        .padding(20)
        .frame(minWidth: 640, idealWidth: 760, minHeight: 440, idealHeight: 580)
        .fileExporter(isPresented: $exporting, document: baseline, contentType: .json,
                      defaultFilename: "逐句回听基线.json") { result in
            if case .failure = result { notice = "无法保存逐句基线，请检查目标目录。" }
        }
        .task(id: ReadbackSource(project: ObjectIdentifier(project), segmentIDs: segmentIDs,
                                 refresh: refresh, properNames: properNames)) {
            review.cancel()
            stopPlayback()
            loading = true
            notice = nil
            let load = Task.detached { [project, segmentIDs, properNames] in
                let items = try ReadbackController.lines(project: project, ids: segmentIDs)
                let resolved = properNames.isEmpty
                    ? (try? project.characters().flatMap { [$0.name] + $0.aliases }) ?? []
                    : properNames
                return (items, resolved)
            }
            let result = await withTaskCancellationHandler { await load.result } onCancel: { load.cancel() }
            guard !Task.isCancelled else { return }
            switch result {
            case .success(let loaded):
                lines = loaded.0
                names = loaded.1
            case .failure:
                lines = []
                notice = "无法读取项目音频，请检查项目后刷新。"
            }
            loading = false
        }
        .onDisappear {
            review.cancel()
            stopPlayback()
        }
    }

    private func row(_ line: ReadbackLine) -> some View {
        let result = review.comparisons[line]
        return VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text("第 \(line.index + 1) 句").font(.headline)
                if review.current == line {
                    Text("识别中…").foregroundStyle(.secondary)
                } else if review.kept.contains(line) {
                    Text("已保留").foregroundStyle(.secondary)
                } else if let result {
                    if result.issues.isEmpty {
                        Label("一致", systemImage: "checkmark.circle").foregroundStyle(.green)
                    } else {
                        Label("待复核", systemImage: "exclamationmark.circle").foregroundStyle(.orange)
                    }
                }
                Spacer()
                Button(playing == line.id ? "停止" : "试听") { play(line) }
                Button(result == nil ? "检查" : "重新检查") {
                    review.check([line], project: project, properNames: names, hold: renderHold)
                }.disabled(review.running)
                if let onSelect {
                    Button("定位") {
                        onSelect(line.id)
                        dismiss()
                    }
                }
            }
            Text("朗读稿　\(line.spoken)").textSelection(.enabled)
            if let error = review.failures[line] {
                Text(error).foregroundStyle(.red)
            } else if let result {
                Text("识别稿　\(result.transcript.isEmpty ? "（空）" : result.transcript)")
                    .foregroundStyle(.secondary).textSelection(.enabled)
                ForEach(Array(result.issues.enumerated()), id: \.offset) { _, issue in
                    Text(mark(issue)).font(.callout).foregroundStyle(.orange).textSelection(.enabled)
                }
                if !result.issues.isEmpty {
                    Button(review.kept.contains(line) ? "撤销保留" : "保留原音频") { review.toggleKeep(line) }
                }
            }
        }
        .buttonStyle(.borderless)
    }

    private func mark(_ issue: ReadbackComparison.Issue) -> String {
        var labels = [issue.kind.rawValue]
        if issue.number { labels.append("数字") }
        if let name = issue.properName { labels.append("专名「\(name)」") }
        let before = issue.expected.isEmpty ? "∅" : issue.expected
        let after = issue.heard.isEmpty ? "∅" : issue.heard
        return labels.joined(separator: " · ") + "　\(before) → \(after)"
    }

    private func play(_ line: ReadbackLine) {
        let stopping = playing == line.id
        stopPlayback()
        guard !stopping else { return }
        onAudition?()
        notice = nil
        do {
            let audio = try AVAudioPlayer(contentsOf: line.audio)
            guard audio.play() else { throw CocoaError(.fileReadCorruptFile) }
            player = audio
            playing = line.id
            playback = Task {
                while !Task.isCancelled && audio.isPlaying {
                    try? await Task.sleep(for: .milliseconds(150))
                }
                if !Task.isCancelled { stopPlayback() }
            }
        } catch {
            notice = "无法播放这句音频，请刷新后重试。"
        }
    }

    private func stopPlayback() {
        playback?.cancel()
        playback = nil
        player?.stop()
        player = nil
        playing = nil
    }
}

private struct ReadbackDocument: FileDocument {
    static let readableContentTypes: [UTType] = [.json]
    let rows: [ReadbackBaseline]

    init(rows: [ReadbackBaseline]) { self.rows = rows }

    init(configuration: ReadConfiguration) throws {
        rows = try JSONDecoder().decode([ReadbackBaseline].self, from: configuration.file.regularFileContents ?? Data())
    }

    func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        return FileWrapper(regularFileWithContents: try encoder.encode(rows))
    }
}
