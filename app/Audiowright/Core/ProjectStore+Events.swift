// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

/// 渲染事件 → 句子状态、失败原因；章 / 全书进度按需异步重算（同一时刻只跑一个查询）。
extension ProjectStore {
    func apply(_ events: [CoreEvent]) {
        var next = segments
        var touched: Set<Int64> = []
        var progressed = false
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
                touched.insert(chapter)
            case .progress, .idle:
                progressed = true
            default:
                break
            }
        }
        if next != segments { segments = next }
        if !touched.isEmpty { scheduleChapterRefresh(touched) }
        if progressed || !touched.isEmpty { scheduleBookRefresh() }
    }

    private func set(_ list: inout [SegmentInfo], _ id: Int64, _ status: SegmentStatus) {
        guard let i = segmentIndex[id], i < list.count, list[i].status != status else { return }
        var s = list[i]
        s.status = status
        list[i] = s
    }

    func refreshAllStatuses() async {
        let project = project
        let ids = chapters.map(\.id)
        let result: ([(Int64, RenderStatus)], RenderStatus)
        do {
            result = try await Task.detached {
                (try ids.map { ($0, try project.chapterRenderStatus(chapterId: $0)) }, try project.bookRenderStatus())
            }.value
        } catch {
            banner = "读取渲染进度失败：\(CoreErrorText.message(error))"
            return
        }
        chapterStatus = Dictionary(uniqueKeysWithValues: result.0)
        bookStatus = result.1
    }

    func scheduleChapterRefresh(_ ids: Set<Int64>) {
        pendingChapterRefresh.formUnion(ids)
        guard !refreshingChapters else { return }
        refreshingChapters = true
        Task { await drainChapterRefresh() }
    }

    private func drainChapterRefresh() async {
        let project = project
        while !pendingChapterRefresh.isEmpty {
            let ids = Array(pendingChapterRefresh)
            pendingChapterRefresh = []
            do {
                let fresh = try await Task.detached {
                    try ids.map { ($0, try project.chapterRenderStatus(chapterId: $0)) }
                }.value
                for (id, status) in fresh { chapterStatus[id] = status }
            } catch {
                banner = "读取章节进度失败：\(CoreErrorText.message(error))"
            }
        }
        refreshingChapters = false
    }

    func scheduleBookRefresh() {
        bookRefreshQueued = true
        guard !refreshingBook else { return }
        refreshingBook = true
        Task { await drainBookRefresh() }
    }

    private func drainBookRefresh() async {
        let project = project
        while bookRefreshQueued {
            bookRefreshQueued = false
            do {
                bookStatus = try await Task.detached { try project.bookRenderStatus() }.value
            } catch {
                banner = "读取全书进度失败：\(CoreErrorText.message(error))"
            }
        }
        refreshingBook = false
    }

    /// 卷的进度：卷内各章状态之和。
    func volumeStatus(_ volumeID: Int64) -> RenderStatus {
        chapters(in: volumeID).reduce(RenderStatus(total: 0, ready: 0, failed: 0, rendering: 0, estRemainingMs: 0)) { acc, c in
            guard let s = chapterStatus[c.id] else { return acc }
            return RenderStatus(total: acc.total + s.total, ready: acc.ready + s.ready, failed: acc.failed + s.failed,
                                rendering: acc.rendering + s.rendering, estRemainingMs: acc.estRemainingMs + s.estRemainingMs)
        }
    }

    /// 全书完成度 0…1。
    var bookFraction: Double {
        guard let s = bookStatus, s.total > 0 else { return 0 }
        return Double(s.ready) / Double(s.total)
    }
}
