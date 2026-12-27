// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation
import Observation

/// 一个打开的项目：书的摘要、卷章、当前章的句子（按页加载）、句子级状态和失败原因。
/// Project 的方法是同步数据库读写，一律放后台线程。
@Observable
@MainActor
final class ProjectStore {
    nonisolated static let pageSize: UInt32 = 200

    let project: Project
    let url: URL
    var summary: ProjectSummary
    var volumes: [VolumeInfo]
    var chapters: [ChapterInfo]
    var structure: ProjectStructure
    var voiceID: String
    /// 本书的角色（旁白在前）。
    var characters: [CharacterInfo] = [] {
        didSet {
            characterRows = Dictionary(characters.enumerated().map { ($1.id, $0) }, uniquingKeysWith: { a, _ in a })
            castRevision += 1
        }
    }
    /// 角色每重读一次加一：改过说话人、应用选角之后，按它重数本章角色。
    var castRevision = 0
    /// 当前章每个角色说了几句台词（正文分页读，不能只数已显示的）。
    var chapterSpeakers: [Int64: Int] = [:]
    /// 角色 id → 在 `characters` 里的下标。每个句子行都要查，角色上千时不能逐个找。
    private(set) var characterRows: [Int64: Int] = [:]
    /// 单人（全书一个声音、不带情绪）/ 多人（按角色配音）。
    var narrationMode: NarrationMode = .single

    var selectedChapterID: Int64?
    var segments: [SegmentInfo] = [] { didSet { reindex() } }
    var hasMore = false
    var isLoadingPage = false

    var failureReasons: [Int64: String] = [:]
    @ObservationIgnored var onChapterReady: ((Int64) -> Void)?
    var chapterStatus: [Int64: RenderStatus] = [:]
    var bookStatus: RenderStatus?
    var banner: String?

    var selectedSegmentID: Int64?
    var editingSegmentID: Int64?
    var expandedSegmentID: Int64?
    /// 请编辑器把这一句滚到可见处（从导出面板跳过来时）。
    var scrollRequest: Int64?

    @ObservationIgnored var segmentIndex: [Int64: Int] = [:]
    @ObservationIgnored var pendingChapterRefresh: Set<Int64> = []
    @ObservationIgnored var refreshingChapters = false
    @ObservationIgnored var lastStatusQuery: ContinuousClock.Instant?
    /// 事件触发的章进度查询最小间隔。
    @ObservationIgnored var statusRefreshInterval: Duration = .seconds(1)
    /// 事件触发的进度查询次数（测试用来确认节流）。
    @ObservationIgnored var statusQueryCount = 0

    private init(project: Project, url: URL, summary: ProjectSummary, volumes: [VolumeInfo],
                 chapters: [ChapterInfo], voiceID: String?) {
        self.project = project
        self.url = url
        self.summary = summary
        self.volumes = volumes
        self.chapters = chapters
        self.structure = summary.structure
        self.voiceID = voiceID ?? VoiceCatalog.defaultID
    }

    /// 打开项目并选中第一个朗读的正文章。外置盘没挂载等错误原样抛出（用 CoreErrorText 显示）。
    static func open(url: URL) async throws -> ProjectStore {
        let path = url.path
        let loaded = try await Task.detached {
            let p = try Project.open(path: path)
            return (p, try p.summary(), try p.volumes(), try p.chapters(), try p.defaultVoiceId(),
                    try p.characters(), try p.narrationMode())
        }.value
        let store = ProjectStore(project: loaded.0, url: url, summary: loaded.1, volumes: loaded.2,
                                 chapters: loaded.3, voiceID: loaded.4)
        store.characters = loaded.5
        store.narrationMode = loaded.6
        let first = store.chapters.first { $0.kind == .body && $0.narrate } ?? store.chapters.first
        if let first { await store.selectChapter(first.id) }
        await store.refreshAllStatuses()
        return store
    }

    var selectedChapter: ChapterInfo? { chapters.first { $0.id == selectedChapterID } }

    func segment(_ id: Int64) -> SegmentInfo? { segmentIndex[id].map { segments[$0] } }

    func chapters(in volumeID: Int64?) -> [ChapterInfo] { chapters.filter { $0.volumeId == volumeID } }

    // MARK: - 章节与分页

    func selectChapter(_ id: Int64) async {
        selectedChapterID = id
        segments = []
        chapterSpeakers = [:]
        hasMore = true
        isLoadingPage = false
        selectedSegmentID = nil
        editingSegmentID = nil
        expandedSegmentID = nil
        await loadNextPage()
        scheduleChapterRefresh([id])
    }

    /// 读下一页（200 句）。换了章或正在读时什么也不做。
    func loadNextPage() async {
        guard let chapter = selectedChapterID, hasMore, !isLoadingPage else { return }
        isLoadingPage = true
        let offset = UInt32(segments.count)
        let project = project
        do {
            let page = try await Task.detached {
                try project.segments(chapterId: chapter, offset: offset, limit: Self.pageSize)
            }.value
            guard selectedChapterID == chapter, UInt32(segments.count) == offset else { return }
            segments += page
            hasMore = page.count == Int(Self.pageSize)
        } catch {
            hasMore = false
            banner = CoreErrorText.message(error)
        }
        isLoadingPage = false
    }

    /// 确保本章已读入某句（播放高亮跑到后面的分页时用）：没读到就继续往下读，直到读到或读完。
    func ensureLoaded(_ id: Int64) async -> Bool {
        let chapter = selectedChapterID
        while segmentIndex[id] == nil, hasMore, selectedChapterID == chapter {
            if isLoadingPage {
                try? await Task.sleep(for: .milliseconds(20))
            } else {
                await loadNextPage()
            }
        }
        return segmentIndex[id] != nil
    }

    /// 重新读已加载的这些句子（换声音后状态变了）。
    func reloadLoadedSegments() async {
        guard let chapter = selectedChapterID else { return }
        let count = UInt32(max(segments.count, Int(Self.pageSize)))
        let project = project
        do {
            let page = try await Task.detached { try project.segments(chapterId: chapter, offset: 0, limit: count) }.value
            guard selectedChapterID == chapter else { return }
            segments = page
            hasMore = page.count == Int(count)
        } catch {
            banner = CoreErrorText.message(error)
        }
    }

    // MARK: - 编辑

    /// 改一句原文；重新分句时这一句换成返回的多句。
    func updateText(_ id: Int64, _ text: String) async -> Bool {
        let project = project
        do {
            let fresh = try await Task.detached { try project.updateSegmentText(id: id, newRaw: text) }.value
            if let i = segmentIndex[id] {
                segments = Array(segments[..<i]) + fresh + Array(segments[(i + 1)...])
                if selectedSegmentID == id { selectedSegmentID = fresh.first?.id }
                if expandedSegmentID == id { expandedSegmentID = fresh.first?.id }
                if fresh.count > 1 { await reloadLoadedSegments() }
            }
            failureReasons[id] = nil
            editingSegmentID = nil
            castRevision += 1
            return true
        } catch {
            banner = CoreErrorText.message(error)
            return false
        }
    }

    /// 人工覆盖朗读文本（不改原文）。
    func setSpokenText(_ id: Int64, _ text: String) async -> Bool {
        let project = project
        do {
            let fresh = try await Task.detached {
                try project.setSpokenText(id: id, text: text)
                return try project.segment(id: id)
            }.value
            replace(fresh)
            return true
        } catch {
            banner = CoreErrorText.message(error)
            return false
        }
    }

    func setStructure(_ s: ProjectStructure) async {
        let project = project
        do {
            let (summary, chapters) = try await Task.detached {
                try project.setStructure(structure: s)
                return (try project.summary(), try project.chapters())
            }.value
            self.summary = summary
            self.chapters = chapters
            structure = s
            recomputeBookStatus()
        } catch {
            banner = CoreErrorText.message(error)
        }
    }

    /// 换书的旁白声音（没有渲染器在运行时用）：写库后刷新句子和进度。
    func setVoice(_ id: String) async -> Bool {
        guard await writeVoice(id) else { return false }
        await refreshAfterStaleChange()
        return true
    }

    /// 只写库：已合成的句子变成过时。渲染器运行时必须先停掉它再调（见 RenderController.changeVoice），
    /// 否则旧渲染器会按旧声音从缓存把过时句标回就绪。
    func writeVoice(_ id: String) async -> Bool {
        let project = project
        do {
            _ = try await Task.detached { try project.setDefaultVoiceId(voiceId: id) }.value
            voiceID = id
            return true
        } catch {
            banner = CoreErrorText.message(error)
            return false
        }
    }

    /// 大量句子变成过时（换声音、换模型档位）后，重读已加载的句子和各章进度。
    func refreshAfterStaleChange() async {
        await reloadLoadedSegments()
        await refreshAllStatuses()
    }

    func replace(_ fresh: SegmentInfo) {
        guard let i = segmentIndex[fresh.id] else { return }
        var next = segments
        next[i] = fresh
        segments = next
    }

    private func reindex() {
        segmentIndex = Dictionary(uniqueKeysWithValues: segments.enumerated().map { ($1.id, $0) })
    }
}
