// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

/// 一章的时间线（毫秒，含章首停顿）：按播放位置找当前句、找某句起点和前后句。
/// 未全部就绪时只含已就绪前缀（`complete == false`）。
struct PlaybackTimeline: Sendable, Equatable {
    let entries: [TimelineEntry]
    let durationMs: UInt64
    let complete: Bool
    /// 第一处缺音频的句子，已按播放规则排除停顿、空白和跳过的失败句。
    let firstUnreadyID: Int64?
    /// 播放时跳过的合成失败句及其位置。
    let skipped: [SkippedSegment]
    private let index: [Int64: Int]

    init(_ timeline: ChapterTimeline) {
        entries = timeline.entries
        durationMs = timeline.durationMs
        complete = timeline.complete
        firstUnreadyID = timeline.firstUnreadyId
        skipped = timeline.skipped
        index = Dictionary(timeline.entries.enumerated().map { ($1.segmentId, $0) }, uniquingKeysWith: { a, _ in a })
    }

    /// 最后一个起点不晚于 ms 的句子（句间停顿里保持上一句）；第一句之前为 nil。
    func segment(at ms: UInt64) -> Int64? {
        var lo = 0
        var hi = entries.count
        while lo < hi {
            let mid = (lo + hi) / 2
            if entries[mid].startMs <= ms { lo = mid + 1 } else { hi = mid }
        }
        return lo == 0 ? nil : entries[lo - 1].segmentId
    }

    func start(of id: Int64) -> UInt64? { index[id].map { entries[$0].startMs } }

    func contains(_ id: Int64) -> Bool { index[id] != nil }

    /// 前后第 offset 句；越界为 nil。
    func neighbor(of id: Int64, offset: Int) -> Int64? {
        guard let i = index[id], entries.indices.contains(i + offset) else { return nil }
        return entries[i + offset].segmentId
    }

    /// 时间线里最后一句的结束位置。
    var lastEndMs: UInt64 { entries.last?.endMs ?? 0 }
}

/// 输出帧和章内帧以各自采样率计数，换流时只在最后一步换算，避免逐块截断到毫秒。
struct PlaybackCursor: Sendable {
    let frame: UInt64
    let rate: UInt32

    /// 裁掉后台定位和拉块期间旧队列已播过的部分。整块都已过期时返回 nil。
    func remaining(_ block: AudioBlock) throws -> AudioBlock? {
        guard case .audio = block.state else { return block }
        guard block.sampleRate > 0, block.channels == 1 || block.channels == 2 else {
            throw AudioOutputError.format
        }
        let now = frame * UInt64(block.sampleRate) / UInt64(rate)
        guard now > block.startFrame else { return block }
        let stride = Int(block.channels) * MemoryLayout<Float>.size
        let skip = now - block.startFrame
        guard skip < UInt64(block.pcmF32le.count / stride) else { return nil }
        var result = block
        result.pcmF32le = block.pcmF32le.dropFirst(Int(skip) * stride)
        result.startFrame = now
        result.startMs = now * 1_000 / UInt64(block.sampleRate)
        return result
    }
}

/// ChapterStream 的后台包装：打开和拉块都是阻塞调用（读缓存、做计划），放到后台线程。
/// 播放一律跳过合成失败的句子（导出仍然对它们报错）；流和时间线用同一选项，计划才一致。
final class BlockFetcher: Sendable {
    private let stream: ChapterStream

    static let options = StreamOptions(skipFailed: true)

    private init(stream: ChapterStream) { self.stream = stream }

    static func open(project: Project, chapter: Int64, startMs: UInt64) async throws -> BlockFetcher {
        let stream = try await Task.detached {
            try ChapterStream.openWith(project: project, chapterId: chapter, startMs: startMs, opts: options)
        }.value
        return BlockFetcher(stream: stream)
    }

    /// 缺素材而静音的音轨，人声照常播放。没有时为 nil。
    func soundNotice() async -> String? {
        let stream = stream
        let lost = await Task.detached { ((try? stream.mixIssues()) ?? []).filter { $0.kind == .missingSound } }.value
        guard let first = lost.first else { return nil }
        let more = lost.count > 1 ? "（另有 \(lost.count - 1) 条）" : ""
        return first.message + more + "。已静音，人声照常播放"
    }

    func next(maxMs: UInt32, from cursor: PlaybackCursor? = nil) async throws -> AudioBlock {
        let stream = stream
        return try await Task.detached {
            if let cursor { try stream.seekFrame(frame: cursor.frame, sourceRate: cursor.rate) }
            return try stream.nextBlock(maxMs: maxMs)
        }.value
    }

    static func timeline(project: Project, chapter: Int64) async throws -> PlaybackTimeline {
        try await Task.detached { PlaybackTimeline(try project.chapterTimelineWith(chapterId: chapter, opts: options)) }.value
    }
}
