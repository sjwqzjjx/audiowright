// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import AppKit
import Foundation
import Observation

/// 音轨编辑单独更新播放计划，不经过重新选角和人声合成队列。
@Observable @MainActor
final class MixSession {
    let store: ProjectStore
    let chapter: Int64
    var lines: [SegmentInfo] = []
    var clips: [MixClip] = []
    var history: EditStatus?
    var error: String?
    var notice: String?
    var busy = false
    var selected: Int64?
    var anchor: Int64?
    var timeline: ChapterTimeline?
    var positions: [Int64: MixPosition] = [:]
    /// 放不进成品的音轨：素材缺失，或锚点已删、范围内没有可朗读的句子。
    var issues: [MixIssue] = []
    /// 改过但还没应用的参数，按音轨保存。切换音轨、页面或刷新都不丢。
    private(set) var drafts: [Int64: Draft] = [:]
    /// 分轨导出前发现的问题，等用户决定。
    var pendingExport: PendingExport?
    var cancellation: CancelToken?
    var refreshPlayer: (() async -> Void)?
    private var generation = 0

    struct Draft: Equatable {
        var settings: MixSettings
        var first: Int64?
        var last: Int64?

        init(_ clip: MixClip) { (settings, first, last) = (clip.settings, clip.first, clip.last) }
    }

    struct PendingExport: Equatable {
        let url: URL
        let issues: [MixIssue]
    }

    /// 打开窗口时固定的章节。
    var chapterInfo: ChapterInfo? { store.chapters.first { $0.id == chapter } }

    func draft(for clip: MixClip) -> Draft { drafts[clip.id] ?? Draft(clip) }

    func keep(_ draft: Draft, for clip: MixClip) {
        drafts[clip.id] = draft == Draft(clip) ? nil : draft
    }

    func discardDrafts() { drafts = [:] }

    /// 逐条应用未保存的参数；有一条失败就停下并保留其余。
    func applyDrafts() async {
        for (id, draft) in drafts.sorted(by: { $0.key < $1.key }) {
            await save(id, first: draft.first, last: draft.last, settings: draft.settings)
            if error != nil { return }
        }
    }

    func issue(for id: Int64) -> MixIssue? { issues.first { $0.clipId == id } }

    init(store: ProjectStore, chapter: Int64) {
        self.store = store
        self.chapter = chapter
        anchor = store.selectedSegmentID
    }

    func reload() async {
        generation += 1
        let ticket = generation
        let project = store.project
        let id = chapter
        do {
            let values = try await Task.detached {
                let status = try project.editStatus()
                let clips = try project.mixClips(chapterId: id)
                var lines: [SegmentInfo] = []
                while true {
                    let page = try project.segments(chapterId: id, offset: UInt32(lines.count), limit: 500)
                    if page.isEmpty { break }
                    lines += page
                }
                return (status, clips, lines)
            }.value
            guard ticket == generation else { return }
            let old = Dictionary(uniqueKeysWithValues: clips.map { ($0.id, Draft($0)) })
            (history, clips, lines) = values
            // 音轨本身变了（应用、撤销、移除）时草稿作废，其他音轨的草稿保留。
            let current = Dictionary(uniqueKeysWithValues: clips.map { ($0.id, Draft($0)) })
            drafts = drafts.filter { id, _ in current[id] != nil && (old[id] == nil || old[id] == current[id]) }
            if !lines.contains(where: { $0.id == anchor }) { anchor = lines.first?.id }
            if !clips.contains(where: { $0.id == selected }) { selected = clips.first?.id }
            timeline = nil
            Task {
                do {
                    let result = try await Task.detached(priority: .utility) {
                        let timeline = try project.chapterTimeline(chapterId: id)
                        let positions = try project.mixPositions(chapterId: id)
                        let issues = try project.mixIssues(chapterId: id)
                        return (timeline, Dictionary(uniqueKeysWithValues: positions.map { ($0.id, $0) }), issues)
                    }.value
                    if ticket == generation { (timeline, positions, issues) = result }
                } catch {
                    if ticket == generation { self.error = CoreErrorText.message(error) }
                }
            }
        } catch {
            if ticket == generation { self.error = CoreErrorText.message(error) }
        }
    }

    static func initial(_ asset: SoundAsset) -> MixSettings {
        let effect = asset.kind == "sfx"
        let music = asset.kind == "music"
        return MixSettings(fingerprint: asset.fingerprint, name: asset.name, kind: asset.kind, frames: asset.frames,
                           rangeMode: effect ? "once" : "scene", offsetMs: 0, durationMs: 5000,
                           gainDb: effect ? -8 : -16, pan: 0, fadeInMs: effect ? 3 : 350,
                           fadeOutMs: effect ? 12 : 600, looping: !effect, loopStart: 0, loopEnd: 0,
                           crossfadeMs: effect ? 0 : 80, freeTail: effect, muted: false,
                           duckDb: music ? 12 : (effect ? 0 : 4), attackMs: 80, releaseMs: 400,
                           lookaheadMs: 80, holdMs: 180)
    }

    /// 音轨增益的允许范围，与核心校验一致。
    static let gainRange: ClosedRange<Float> = -96...12

    /// `gain` 是在默认音量上再加减的 dB。写入成功返回新音轨 id。
    @discardableResult
    func insert(_ asset: SoundAsset, at id: Int64?, gain: Double? = nil) async -> Int64? {
        guard let start = id ?? anchor else { error = "请先选择音效的起始句"; return nil }
        guard lines.contains(where: { $0.id == start }) else {
            error = "建议对应的句子已改变，请重新分析"
            return nil
        }
        var settings = Self.initial(asset)
        let level = settings.gainDb + Float(gain ?? 0)
        settings.gainDb = min(max(level, Self.gainRange.lowerBound), Self.gainRange.upperBound)
        return await save(nil, first: start, last: start, settings: settings, asset: asset)
    }

    /// 只换素材。这条音轨还没应用的参数一并带上。
    @discardableResult
    func replace(_ clip: MixClip, with asset: SoundAsset) async -> Int64? {
        let draft = draft(for: clip)
        var settings = draft.settings
        settings.fingerprint = asset.fingerprint
        settings.frames = asset.frames
        settings.kind = asset.kind
        settings.name = asset.name
        settings.loopStart = 0
        settings.loopEnd = 0
        return await save(clip.id, first: draft.first, last: draft.last, settings: settings, asset: asset)
    }

    @discardableResult
    func save(_ id: Int64?, first: Int64?, last: Int64?, settings: MixSettings, asset: SoundAsset? = nil) async -> Int64? {
        guard let first, lines.contains(where: { $0.id == first }),
              let end = settings.rangeMode == "range" ? last : first else {
            error = "原句已删除，请先重新定位音轨"
            return nil
        }
        let url = store.url
        return await write { project, revision in
            if let asset { _ = try await SoundLibrary.shared.verified(asset, projectURL: url) }
            return try project.saveMixClip(revision: revision, id: id, first: first, last: end, settings: settings)
        }
    }

    func remove(_ id: Int64) async {
        await write { project, revision in
            try project.deleteMixClip(revision: revision, id: id)
            return nil
        }
    }

    func canReplay(redo: Bool) -> Bool {
        guard let label = redo ? history?.redo : history?.undo else { return false }
        return ["编辑音轨", "移除音轨"].contains(label)
    }

    func replay(redo: Bool) async {
        guard canReplay(redo: redo) else { return }
        await write { project, revision in
            try project.replayEdit(revision: revision, redo: redo)
            return nil
        }
    }

    @discardableResult
    private func write(_ body: @escaping @Sendable (Project, Int64) async throws -> Int64?) async -> Int64? {
        guard !busy, let revision = history?.revision else { return nil }
        busy = true
        error = nil
        notice = nil
        defer { busy = false }
        let project = store.project
        do {
            let id = try await Task.detached { try await body(project, revision) }.value
            selected = id ?? selected
            await reload()
            await refreshPlayer?()
            return id
        } catch {
            self.error = CoreErrorText.message(error)
            await reload()
            return nil
        }
    }

    /// 有音轨放不进来时先记下清单让用户决定，`accepting` 为 true 时照样导出，缺的静音并写进清单文件。
    func export(to url: URL, accepting: Bool = false) async {
        guard !busy else { return }
        let token = CancelToken()
        cancellation = token
        busy = true
        error = nil
        notice = nil
        defer { busy = false; cancellation = nil }
        let project = store.project
        let id = chapter
        do {
            let found = try await Task.detached(priority: .userInitiated) { try project.mixIssues(chapterId: id) }.value
            issues = found
            if !found.isEmpty, !accepting {
                pendingExport = PendingExport(url: url, issues: found)
                return
            }
            let result = try await Task.detached(priority: .userInitiated) {
                try project.exportStems(chapterId: id, destination: url.path, cancel: token, acceptMixIssues: accepting)
            }.value
            let lost = found.isEmpty ? "" : "其中 \(found.count) 条原音轨未能放入，见 manifest.json。"
            notice = "已导出 \(result.files.count) 条音轨，每轨 \(result.frames) 帧。" + lost
            NSWorkspace.shared.activateFileViewerSelecting([url])
        } catch {
            if !token.isCancelled() { self.error = CoreErrorText.message(error) }
        }
    }
}
