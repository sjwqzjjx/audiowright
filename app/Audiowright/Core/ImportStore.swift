// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation
import Observation

/// 导入向导的状态：打开源文件 → 预览与编辑 → 语言、声音、位置 → 建项目（可取消）。
/// ImportSession 的方法是同步的，一律放到后台线程调用。
@Observable
@MainActor
final class ImportStore {
    enum Phase: Equatable {
        case idle, opening, ready, creating, done(ProjectSummary), cancelled, failed(String)
    }

    /// 0 选文件；1 确认分章；2 语言与声音；3 建项目进度
    var step = 0
    var phase: Phase = .idle
    var fileURL: URL?
    var preview: ImportPreview?
    var selectedNodeID: UInt32?
    var structure: ProjectStructure = .flat
    var language = "zh"
    var voiceID = VoiceCatalog.defaultID
    /// 单人朗读 / 多人演播；进最后一步时按推荐预选，用户改过之后不再跟着推荐变。
    private(set) var narrationMode: NarrationMode = .single
    private(set) var advice: NarrationAdvice?
    @ObservationIgnored private var narrationChosen = false
    var destinationDirectory: URL
    var editError: String?
    var progress: (done: UInt32, total: UInt32) = (0, 0)

    @ObservationIgnored var session: ImportSession?
    @ObservationIgnored private var cancelToken: CancelToken?

    init(projectsDirectory: URL) {
        destinationDirectory = projectsDirectory
    }

    // MARK: - 汇总

    var chapters: [PreviewNode] { preview?.nodes.filter { $0.kind == .chapter } ?? [] }
    var narratedChapters: [PreviewNode] { chapters.filter(\.narrate) }
    var narratedChapterCount: Int { narratedChapters.count }
    var narratedChars: UInt64 { narratedChapters.reduce(0) { $0 + UInt64($1.charCount) } }
    var narratedDurationMs: UInt64 { narratedChapters.reduce(0) { $0 + $1.estDurationMs } }
    var selectedNode: PreviewNode? { preview?.nodes.first { $0.id == selectedNodeID } }

    /// 项目目录下的“书名.awproj”；已有同名时依次试“书名 2”“书名 3”…
    var destinationURL: URL {
        let base = Self.safeName(preview?.title ?? "")
        let fm = FileManager.default
        var n = 1
        while true {
            let name = n == 1 ? base : "\(base) \(n)"
            let url = destinationDirectory.appendingPathComponent("\(name).awproj", isDirectory: true)
            if !fm.fileExists(atPath: url.path) { return url }
            n += 1
        }
    }

    static func safeName(_ title: String) -> String {
        let cleaned = title.replacingOccurrences(of: "/", with: "-").replacingOccurrences(of: ":", with: "-")
            .trimmingCharacters(in: .whitespacesAndNewlines.union(CharacterSet(charactersIn: ".")))
        return cleaned.isEmpty ? "未命名" : String(cleaned.prefix(80))
    }

    // MARK: - 打开

    func open(_ url: URL) async {
        fileURL = url
        phase = .opening
        editError = nil
        let path = url.path
        do {
            let isPdf = url.pathExtension.lowercased() == "pdf"
            let (session, preview) = try await Task.detached {
                let s = isPdf ? try Self.openPdf(path: path) : try ImportSession.open(path: path)
                return (s, s.preview())
            }.value
            self.session = session
            self.preview = preview
            structure = preview.hasVolumes ? .volumes : .flat
            language = preview.language
            voiceID = VoiceCatalog.ordered(for: preview.language).first?.id ?? VoiceCatalog.defaultID
            selectedNodeID = nil
            advice = nil
            narrationChosen = false
            narrationMode = .single
            phase = .ready
            step = 1
        } catch {
            session = nil
            preview = nil
            phase = .failed(CoreErrorText.message(error))
            step = 0
        }
    }

    /// PDF 先用 PDFKit 抽文字和书签，再交给核心按页组装（核心不直接解析 PDF）。
    nonisolated private static func openPdf(path: String) throws -> ImportSession {
        let x = try PdfExtractor.extract(url: URL(fileURLWithPath: path))
        return try ImportSession.importPdfExtracted(sourcePath: path, pages: x.pages, outline: x.outline, meta: x.meta)
    }

    // MARK: - 建项目

    func create() async -> ProjectSummary? {
        guard let session, phase != .creating else { return nil }
        let dest = destinationURL
        let token = CancelToken()
        cancelToken = token
        progress = (0, UInt32(narratedChapterCount))
        phase = .creating
        step = 3
        let relay = ProgressRelay { [weak self] done, total in self?.progress = (done, total) }
        let options = ProjectCreateOptions(structure: structure, language: language)
        let voice = voiceID
        let mode = narrationMode
        do {
            try FileManager.default.createDirectory(at: destinationDirectory, withIntermediateDirectories: true)
            let summary = try await session.createProject(dest: dest.path, options: options, listener: relay, cancel: token)
            try await Task.detached {
                let project = try Project.open(path: summary.path)
                _ = try project.setDefaultVoiceId(voiceId: voice)
                _ = try project.setNarrationMode(mode: mode)
            }.value
            phase = .done(summary)
            return summary
        } catch ProjectError.Cancelled {
            phase = .cancelled
            step = 2
        } catch {
            phase = .failed(CoreErrorText.message(error))
            step = 2
        }
        return nil
    }

    func cancel() { cancelToken?.cancel() }

    // MARK: - 单人 / 多人

    /// 进最后一步前：按当前分章（只算朗读章）统计引号台词，给出推荐；用户没选过时预选推荐。
    func prepareNarrationChoice() async {
        guard let session else { return }
        let stats = await Task.detached { session.dialogueStats() }.value
        let fresh = NarrationAdvice(stats)
        advice = fresh
        if !narrationChosen { narrationMode = fresh.mode }
    }

    func chooseNarration(_ mode: NarrationMode) {
        narrationMode = mode
        narrationChosen = true
    }
}

/// 建项目进度：Rust 后台线程回调，转到主线程。
private final class ProgressRelay: ImportProgressListener, @unchecked Sendable {
    private let update: @MainActor @Sendable (UInt32, UInt32) -> Void

    init(_ update: @escaping @MainActor @Sendable (UInt32, UInt32) -> Void) { self.update = update }

    func onProgress(doneChapters: UInt32, totalChapters: UInt32, chars: UInt64) {
        let update = update
        Task { @MainActor in update(doneChapters, totalChapters) }
    }
}
