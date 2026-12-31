// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

extension RenderStatus {
    var readyFraction: Double {
        total > 0 ? Double(ready) / Double(total) : 0
    }
}

/// 渲染事件 → 句子状态、失败原因；有变化的章在后台节流重查，全书进度由各章相加（不扫全书）。
extension ProjectStore {
    func apply(_ events: [CoreEvent]) {
        var next = segments
        var touched: Set<Int64> = []
        for event in events {
            switch event {
            case let .segmentStarted(id, chapter):
                set(&next, id, .rendering)
                touched.insert(chapter)
            case let .segmentReady(id, chapter, _, _):
                set(&next, id, .ready)
                failureReasons[id] = nil
                touched.insert(chapter)
            case let .segmentRenderFailed(id, chapter, message, willRetry):
                if !willRetry {
                    set(&next, id, .failed)
                    failureReasons[id] = message
                }
                touched.insert(chapter)
            case let .chapterReady(chapter):
                onChapterReady?(chapter)
                touched.insert(chapter)
            default:
                break
            }
        }
        if next != segments { segments = next }
        // 只重查有变化的章；全书进度由各章相加，不再每批扫全书
        if !touched.isEmpty { scheduleChapterRefresh(touched) }
    }

    private func set(_ list: inout [SegmentInfo], _ id: Int64, _ status: SegmentStatus) {
        guard let i = segmentIndex[id], i < list.count, list[i].status != status else { return }
        var s = list[i]
        s.status = status
        list[i] = s
    }

    /// 打开项目、换声音 / 档位后：逐章查一次，全书进度由各章相加。
    func refreshAllStatuses() async {
        let project = project
        let ids = chapters.map(\.id)
        do {
            let rows = try await Task.detached {
                try ids.map { ($0, try project.chapterRenderStatus(chapterId: $0)) }
            }.value
            chapterStatus = Dictionary(uniqueKeysWithValues: rows)
            recomputeBookStatus()
        } catch {
            banner = "读取渲染进度失败：\(CoreErrorText.message(error))"
        }
    }

    /// 记下要重查的章。查询在后台做，相邻两次至少隔 statusRefreshInterval（大书合成时事件每 100 ms 一批）。
    func scheduleChapterRefresh(_ ids: Set<Int64>) {
        pendingChapterRefresh.formUnion(ids)
        guard !refreshingChapters else { return }
        refreshingChapters = true
        Task { await drainChapterRefresh() }
    }

    private func drainChapterRefresh() async {
        let project = project
        while !pendingChapterRefresh.isEmpty {
            if let last = lastStatusQuery {
                let wait = last + statusRefreshInterval - .now
                if wait > .zero { try? await Task.sleep(for: wait) }
            }
            let ids = Array(pendingChapterRefresh)
            pendingChapterRefresh = []
            statusQueryCount += 1
            lastStatusQuery = .now
            do {
                let fresh = try await Task.detached {
                    try ids.map { ($0, try project.chapterRenderStatus(chapterId: $0)) }
                }.value
                for (id, status) in fresh { chapterStatus[id] = status }
                recomputeBookStatus()
            } catch {
                banner = "读取章节进度失败：\(CoreErrorText.message(error))"
            }
        }
        refreshingChapters = false
    }

    /// 全书和分卷都只汇总参与朗读的章节，与核心的渲染范围一致。
    private func narratedStatus(in chapters: [ChapterInfo]) -> RenderStatus {
        let zero = RenderStatus(total: 0, ready: 0, failed: 0, rendering: 0, estRemainingMs: 0)
        return chapters.reduce(zero) { acc, c in
            guard c.narrate, let s = chapterStatus[c.id] else { return acc }
            return RenderStatus(total: acc.total + s.total, ready: acc.ready + s.ready, failed: acc.failed + s.failed,
                                rendering: acc.rendering + s.rendering, estRemainingMs: acc.estRemainingMs + s.estRemainingMs)
        }
    }

    func recomputeBookStatus() {
        let sum = narratedStatus(in: chapters)
        if sum != bookStatus { bookStatus = sum }
    }

    func volumeStatus(_ volumeID: Int64) -> RenderStatus {
        narratedStatus(in: chapters(in: volumeID))
    }

    /// 全书完成度 0…1。
    var bookFraction: Double { bookStatus?.readyFraction ?? 0 }
}
