// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import AWInference
import AWInferenceProtocol
import Foundation
import Observation

/// 按实际朗读稿和缓存版本保存逐句基线。保留操作仅确认本轮差异，不修改项目或触发重渲染。
struct ReadbackLine: Identifiable, Hashable, Sendable {
    let id: Int64
    let index: UInt32
    let spoken: String
    let language: String
    let audio: URL
}

/// 手动导出时只写缓存文件名，避免暴露项目所在目录。
struct ReadbackBaseline: Codable {
    let segmentID: Int64
    let language: String
    let audioFile: String
    let comparison: ReadbackComparison
    let kept: Bool
}

@MainActor
@Observable
final class ReadbackController {
    private(set) var comparisons: [ReadbackLine: ReadbackComparison] = [:]
    private(set) var kept: Set<ReadbackLine> = []
    private(set) var failures: [ReadbackLine: String] = [:]
    private(set) var current: ReadbackLine?
    private(set) var progress = ""
    private(set) var error: String?
    /// 低内存档回听期间暂停渲染；连续重跑时保持同一次暂停，不来回恢复。
    private(set) var pausesRendering = false
    @ObservationIgnored private var hold: ReadbackRenderHold?
    @ObservationIgnored private var task: Task<Void, Never>?
    /// “暂停合成并等在飞的句子”这一步。放在不随回听任务取消的独立任务里：
    /// 重跑、刷新时新一轮接着等它，不会跳过等待直接加载识别模型。
    @ObservationIgnored private var beginTask: Task<Void, Never>?
    @ObservationIgnored private var generation = UUID()

    var running: Bool { current != nil }

    func needsReview(_ line: ReadbackLine) -> Bool {
        !kept.contains(line) && comparisons[line]?.issues.isEmpty == false
    }

    func toggleKeep(_ line: ReadbackLine) {
        if kept.contains(line) { kept.remove(line) }
        else if needsReview(line) { kept.insert(line) }
    }

    func ordered(_ lines: [ReadbackLine]) -> [ReadbackLine] {
        lines.filter(needsReview) + lines.filter { !needsReview($0) }
    }

    func baseline(_ lines: [ReadbackLine]) -> [ReadbackBaseline] {
        lines.compactMap { line in
            guard let comparison = comparisons[line] else { return nil }
            return ReadbackBaseline(segmentID: line.id, language: line.language,
                                    audioFile: line.audio.lastPathComponent,
                                    comparison: comparison, kept: kept.contains(line))
        }
    }

    /// 取消检查并恢复渲染（完成、取消、关闭面板都走这里）。
    func cancel() {
        stop()
        releaseHold()
    }

    private func stop() {
        generation = UUID()
        task?.cancel()
        task = nil
        current = nil
        progress = ""
    }

    private func releaseHold() {
        let held = hold
        hold = nil
        beginTask = nil
        pausesRendering = false
        held?.end()
    }

    /// 按打开回听时快照的句子 ID 从库里读最新的句子（渲染事件改写界面里的句子状态不影响这份列表）。
    nonisolated static func lines(project: Project, ids: [Int64]) throws -> [ReadbackLine] {
        var segments: [SegmentInfo] = []
        for id in ids {
            try Task.checkCancellation()
            // 打开后被删掉（撤销、合并）的句子跳过；其他读库错误由下面读音频路径时抛出
            if let segment = try? project.segment(id: id) { segments.append(segment) }
        }
        return try lines(project: project, segments: segments)
    }

    /// 数据库只读。即使渲染状态刚刷新、页面尚未同步，也只检查有成品缓存的句子。
    nonisolated static func lines(project: Project, segments: [SegmentInfo]) throws -> [ReadbackLine] {
        var result: [ReadbackLine] = []
        for segment in segments where segment.kind != .pause {
            try Task.checkCancellation()
            guard let path = try project.segmentAudioPath(segmentId: segment.id) else { continue }
            result.append(ReadbackLine(id: segment.id, index: segment.idx, spoken: segment.textSpoken,
                                       language: segment.lang, audio: URL(fileURLWithPath: path, isDirectory: false)))
        }
        return result
    }

    func check(_ lines: [ReadbackLine], project: Project, properNames: [String], hold: ReadbackRenderHold? = nil) {
        let root = URL(fileURLWithPath: InferenceConfiguration.current().modelsRoot, isDirectory: true)
        let executable = Bundle.main.bundleURL
            .appendingPathComponent("Contents/XPCServices/InferenceService.xpc/Contents/MacOS/aw-tts-worker")
        run(lines, properNames: properNames, hold: hold) {
            let session = try ReadbackSession(executable: executable, modelsRoot: root)
            return { line in
                try Self.validate(line, project: project)
                let transcript = try await session.transcribe(audio: line.audio, language: line.language)
                try Self.validate(line, project: project)
                return transcript
            }
        }
    }

    /// 识别前后各核对一次：音频或朗读稿变了（重新合成、改了读法）就不能拿旧结论比对。
    nonisolated static func validate(_ line: ReadbackLine, project: Project) throws {
        guard try project.segmentAudioPath(segmentId: line.id) == line.audio.path,
              try project.segment(id: line.id).textSpoken == line.spoken else {
            throw InferenceError(.invalidRequest, staleMessage)
        }
    }

    nonisolated static let staleMessage = "这句的音频或朗读稿已改变，请刷新后重试。"

    typealias Transcribe = @Sendable (ReadbackLine) async throws -> String

    /// 每批只加载一次。切章、刷新或关闭后，即使旧进程迟到也不能覆盖本轮结论。
    func run(_ lines: [ReadbackLine], properNames: [String], hold newHold: ReadbackRenderHold? = nil,
             open: @escaping @Sendable () throws -> Transcribe) {
        stop()
        guard let first = lines.first else { return releaseHold() }
        // 上一轮已经暂停了渲染：沿用，不先恢复再暂停
        if hold == nil, let newHold {
            hold = newHold
            pausesRendering = true
            let begin = newHold.begin
            beginTask = Task { await begin() }
        }
        let waiting = beginTask
        let token = generation
        current = first
        error = nil
        progress = waiting != nil ? "正在暂停合成…" : "正在加载本地模型…"
        task = Task {
            defer {
                if generation == token {
                    current = nil
                    task = nil
                    progress = ""
                    releaseHold()
                }
            }
            do {
                if let waiting {
                    await waiting.value
                    try Task.checkCancellation()
                    if beginTask == waiting { beginTask = nil }
                    progress = "正在加载本地模型…"
                }
                let transcribe = try await Task.detached(priority: .userInitiated, operation: open).value
                for (index, line) in lines.enumerated() {
                    try Task.checkCancellation()
                    current = line
                    progress = "正在回听 \(index + 1) / \(lines.count)"
                    failures[line] = nil
                    do {
                        let text = try await transcribe(line)
                        try Task.checkCancellation()
                        let result = await Task.detached {
                            ReadbackComparison(spoken: line.spoken, transcript: text, properNames: properNames)
                        }.value
                        try Task.checkCancellation()
                        comparisons[line] = result
                        kept.remove(line)
                    } catch let issue as InferenceError where issue.kind == .invalidRequest {
                        try Task.checkCancellation()
                        failures[line] = issue.message
                        comparisons[line] = nil
                        kept.remove(line)
                    }
                }
            } catch {
                guard generation == token, !Task.isCancelled else { return }
                self.error = (error as? InferenceError)?.message ?? "回听失败，请检查本地模型和项目文件。"
            }
        }
    }
}
