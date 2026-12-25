// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Observation

/// 队列面板的两个标签页。取消掉的章哪边都不列。
enum QueueTab: CaseIterable, Sendable {
    case unfinished, done

    var title: String { self == .unfinished ? "未完成" : "已完成" }
    var jobState: JobState { self == .unfinished ? .queued : .done }
}

/// 队列面板的数据：只读当前标签页的前若干章，滚到底再多读一页；总数另查，始终是全部章数。
/// 队列随渲染变化，每次从头重读已显示的那么多章，不按偏移量续读（会漏行或重复）。
@Observable
@MainActor
final class QueueListStore {
    nonisolated static let pageSize = 50

    private(set) var unfinishedCount = 0
    private(set) var doneCount = 0
    private var rowsByTab: [QueueTab: [QueuedChapter]] = [:]
    /// 当前标签页要显示多少章。
    private(set) var limit = QueueListStore.pageSize
    var tab = QueueTab.unfinished {
        didSet {
            guard tab != oldValue else { return }
            resetPaging()
            refresh(immediately: true)
        }
    }
    /// 抽屉是否打开；关着时不查队列，打开时立刻查一次。
    var isVisible = false {
        didSet {
            guard isVisible != oldValue else { return }
            if isVisible { refresh(immediately: true) } else { resetPaging() }
        }
    }

    /// 要排在最前的章（正在合成的、当前章），否则可能落在还没加载的部分。
    @ObservationIgnored var pinned: () -> [Int64] = { [] }
    @ObservationIgnored var onError: (Error) -> Void = { _ in }
    /// 渲染事件引起的重读的最小间隔；用户操作（切换标签、滚到底）不受限制。
    @ObservationIgnored var refreshInterval: Duration = .seconds(1)
    /// 查询次数（测试用来确认只在抽屉打开时查、且节流）。
    @ObservationIgnored private(set) var queryCount = 0

    @ObservationIgnored private let project: Project
    @ObservationIgnored private var lastQuery: ContinuousClock.Instant?
    @ObservationIgnored private var needsRefresh = false
    @ObservationIgnored private var refreshing = false
    @ObservationIgnored private var skipsWait = false
    @ObservationIgnored private var waiting: Task<Void, Never>?
    /// 取消次数：取消之前发出的查询结果作废，免得取消掉的章又冒出来。
    @ObservationIgnored private var cancellations = 0

    init(project: Project) { self.project = project }

    var rows: [QueuedChapter] { rowsByTab[tab] ?? [] }
    var unfinishedRows: [QueuedChapter] { rowsByTab[.unfinished] ?? [] }
    var total: Int { count(tab) }
    var hasMore: Bool { rows.count < total }
    var isEmpty: Bool { unfinishedCount == 0 && doneCount == 0 }

    func count(_ tab: QueueTab) -> Int { tab == .unfinished ? unfinishedCount : doneCount }

    /// 滚到底时调用。上一页还没读到时不重复加。
    func loadMore() {
        guard hasMore, rows.count >= limit else { return }
        limit += Self.pageSize
        refresh(immediately: true)
    }

    /// 点了取消立刻从面板去掉，不等下一次查库；nil 表示全部取消。随后的查询以数据库为准。
    func removeCancelled(_ chapter: Int64?) {
        cancellations += 1
        if let chapter {
            let left = unfinishedRows.filter { $0.chapterId != chapter }
            unfinishedCount = max(0, unfinishedCount - (unfinishedRows.count - left.count))
            rowsByTab[.unfinished] = left
        } else {
            unfinishedCount = 0
            rowsByTab[.unfinished] = []
        }
        refresh()
    }

    func refresh(immediately: Bool = false) {
        guard isVisible else { return }
        needsRefresh = true
        if immediately {
            skipsWait = true
            waiting?.cancel()
        }
        guard !refreshing else { return }
        refreshing = true
        Task { await drain() }
    }

    private func resetPaging() {
        limit = Self.pageSize
        rowsByTab = rowsByTab.mapValues { Array($0.prefix(Self.pageSize)) }
    }

    private func drain() async {
        while needsRefresh && isVisible {
            await waitForInterval()
            needsRefresh = false
            skipsWait = false
            queryCount += 1
            lastQuery = .now
            await query()
        }
        refreshing = false
    }

    private func waitForInterval() async {
        guard !skipsWait, let lastQuery else { return }
        let wait = lastQuery + refreshInterval - .now
        guard wait > .zero else { return }
        let sleep = Task { _ = try? await Task.sleep(for: wait) }
        waiting = sleep
        await sleep.value
        waiting = nil
    }

    private func query() async {
        let (project, tab, first, limit, token) = (project, tab, pinned(), UInt32(limit), cancellations)
        do {
            let page = try await Task.detached {
                try project.queuePage(state: tab.jobState, first: first, limit: limit)
            }.value
            guard token == cancellations else { return }
            publish(page, tab: tab)
        } catch {
            onError(error)
        }
    }

    /// 没变的不写，免得面板白白重绘。
    private func publish(_ page: QueuePage, tab: QueueTab) {
        if rowsByTab[tab] != page.chapters { rowsByTab[tab] = page.chapters }
        if unfinishedCount != Int(page.queued) { unfinishedCount = Int(page.queued) }
        if doneCount != Int(page.done) { doneCount = Int(page.done) }
    }
}
