// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AppKit
import AWCore
import SwiftUI

/// 导出中：阶段说明、进度条、百分比、已写好的文件、取消。
struct ExportProgressView: View {
    @Environment(\.palette) private var p
    let progress: ExportController.Progress
    let onCancel: () -> Void

    var body: some View {
        VStack(spacing: 14) {
            AWIcon("m4b-document", size: 34).foregroundStyle(p.glyph)
            Text(progress.label).font(.system(size: 16, weight: .semibold)).monospacedDigit()
            ProgressBar(value: progress.fraction, tint: p.accent, height: 6).frame(width: 360)
            Text(Format.percent(progress.fraction)).font(.system(size: 13, weight: .medium).monospacedDigit())
                .foregroundStyle(p.text2)
            if !progress.finished.isEmpty {
                Text("已写好：\(progress.finished.joined(separator: "、"))")
                    .font(.system(size: 11.5)).foregroundStyle(p.text3).lineLimit(2).frame(maxWidth: 480)
            }
            Button("取消导出", action: onCancel).buttonStyle(GhostButtonStyle())
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(p.elevated.opacity(0.97))
    }
}

/// 导出完成：文件列表（名称、时长、大小）、在 Finder 中显示。
struct ExportDoneView: View {
    @Environment(\.palette) private var p
    let files: [ExportedFile]

    var body: some View {
        VStack(spacing: 14) {
            AWIcon("status-done", size: 34).foregroundStyle(p.green)
            Text("导出完成，共 \(files.count) 个文件").font(.system(size: 16, weight: .semibold))
            ScrollView {
                VStack(spacing: 4) {
                    ForEach(files, id: \.path) { row($0) }
                }
            }
            .frame(width: 560).frame(maxHeight: 300).fixedSize(horizontal: false, vertical: true)
            if !warnings.isEmpty { warningList }
            Button("在 Finder 中显示") { reveal() }.buttonStyle(GhostButtonStyle())
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(p.elevated.opacity(0.97))
    }

    private func row(_ file: ExportedFile) -> some View {
        HStack(spacing: 10) {
            AWIcon(file.kind == .m4b ? "m4b-document" : "music", size: 14).foregroundStyle(p.glyph)
            Text(URL(fileURLWithPath: file.path).lastPathComponent).font(.system(size: 12.5)).lineLimit(1)
                .truncationMode(.middle)
            if file.srtPath != nil { Chip(title: "SRT") }
            if file.cuePath != nil { Chip(title: "CUE") }
            Spacer()
            Text("\(file.chapters.count) 章 · \(Format.clock(seconds: Double(file.durationMs) / 1000)) · \(size(file))")
                .font(.system(size: 11.5).monospacedDigit()).foregroundStyle(p.text3)
        }
        .padding(.horizontal, 12).frame(height: 32)
        .help("项目修订 \(file.revision) · 工程 \(file.projectFrames) 帧（48 kHz）· 输出 \(file.outputFrames) 帧（\(file.sampleRate) Hz）")
        .background(RoundedRectangle(cornerRadius: 8).fill(p.hover))
    }

    /// 所有文件的非致命提示（去重，例如 ACX 要求没达到、封面读不出）。
    private var warnings: [String] {
        var seen = Set<String>()
        return files.flatMap(\.warnings).filter { seen.insert($0).inserted }
    }

    private static let warningLimit = 6

    private var warningList: some View {
        VStack(alignment: .leading, spacing: 4) {
            ForEach(warnings.prefix(Self.warningLimit), id: \.self) { w in
                HStack(alignment: .top, spacing: 6) {
                    AWIcon("status-needs-review", size: 12).foregroundStyle(p.amber)
                    Text(w).font(.system(size: 11.5)).foregroundStyle(p.text2).fixedSize(horizontal: false, vertical: true)
                }
            }
            if warnings.count > Self.warningLimit {
                Text("还有 \(warnings.count - Self.warningLimit) 条提示").font(.system(size: 11)).foregroundStyle(p.text3)
            }
        }
        .frame(width: 560, alignment: .leading)
    }

    private func size(_ file: ExportedFile) -> String {
        let bytes = (try? FileManager.default.attributesOfItem(atPath: file.path)[.size] as? Int64) ?? 0
        return ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file)
    }

    private func reveal() {
        let urls = files.flatMap { f in [f.path] + [f.srtPath, f.cuePath].compactMap { $0 } }.map { URL(fileURLWithPath: $0) }
        NSWorkspace.shared.activateFileViewerSelecting(urls)
    }
}

/// 导出失败：原因；未就绪时列出句子（可跳过去）、排队合成；超 255 章时给“改用每卷 / 每章”；
/// 有音轨放不进成品时列出音轨，可照样导出。
struct ExportFailedView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let exporter: ExportController
    let failure: ExportController.Failure

    var body: some View {
        VStack(spacing: 14) {
            AWIcon("status-failed", size: 34).foregroundStyle(p.red)
            Text(failure.message).font(.system(size: 14, weight: .semibold)).multilineTextAlignment(.center)
                .frame(maxWidth: 560).fixedSize(horizontal: false, vertical: true)
            if !failure.unready.isEmpty { unreadyList }
            if !failure.mixIssues.isEmpty { mixIssueList }
            HStack(spacing: 10) {
                if failure.suggestSplit {
                    Button("改用\(exporter.suggestedSplit.title)") { exporter.applySuggestedSplit() }
                        .buttonStyle(GhostButtonStyle())
                }
                if !failure.mixIssues.isEmpty {
                    Button("返回") { exporter.backToForm() }.buttonStyle(GhostButtonStyle())
                    Button("仍然导出，这些音轨静音") { exporter.start(acceptMixIssues: true) }
                        .buttonStyle(GhostButtonStyle())
                }
                if failure.unreadyTotal > 0 {
                    Button("排队合成所选范围") {
                        Task {
                            await model.renderExportRange()
                            model.closeExport()
                        }
                    }
                    .buttonStyle(GhostButtonStyle()).disabled(model.renderer == nil)
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(p.elevated.opacity(0.97))
    }

    private var mixIssueList: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 4) {
                ForEach(failure.mixIssues, id: \.clipId) { issue in
                    HStack(alignment: .top, spacing: 8) {
                        AWIcon("status-needs-review", size: 13).foregroundStyle(p.amber)
                        Text(issue.message).font(.system(size: 12.5)).fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 0)
                    }
                    .padding(.horizontal, 12).padding(.vertical, 7)
                    .background(RoundedRectangle(cornerRadius: 8).fill(p.hover))
                }
            }
        }
        .frame(width: 560).frame(maxHeight: 260).fixedSize(horizontal: false, vertical: true)
    }

    private var unreadyList: some View {
        VStack(alignment: .leading, spacing: 4) {
            ForEach(failure.unready, id: \.segmentId) { s in
                HStack(spacing: 10) {
                    AWIcon("status-pending", size: 13).foregroundStyle(p.amber)
                    Text("\(s.chapterTitle) · 第 \(s.segmentIndex) 句").font(.system(size: 12.5)).lineLimit(1)
                    Spacer()
                    Button("跳到这句") { Task { await model.jump(to: s) } }
                        .buttonStyle(QuietButtonStyle())
                }
                .padding(.horizontal, 12).frame(height: 30)
                .background(RoundedRectangle(cornerRadius: 8).fill(p.hover))
            }
            if failure.unreadyTotal > failure.unready.count {
                Text("…还有 \(failure.unreadyTotal - failure.unready.count) 句").font(.system(size: 11.5))
                    .foregroundStyle(p.text3).padding(.leading, 12)
            }
        }
        .frame(width: 480)
    }
}
