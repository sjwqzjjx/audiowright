// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation
import Observation

/// 一章的音效审核记录：读取、分析、修改和插入。
@MainActor
@Observable
final class SoundReviewModel {
    /// 取内置素材并放进项目，没下载的先下载。
    typealias Obtain = @MainActor (BuiltinSound, URL) async throws -> SoundAsset

    private(set) var review = SoundReview()
    private(set) var busy = false
    /// 正在为哪条建议下载内置素材。
    private(set) var fetching: SoundSuggestion.ID?
    /// 审核记录读完之前不能分析或改动，否则会用空历史覆盖。
    private(set) var loaded = false
    var failure: String?
    /// 面板关闭后不再接着插入或生成。
    var active = false
    @ObservationIgnored private let project: Project
    @ObservationIgnored private let url: URL
    @ObservationIgnored private let chapter: Int64?

    @ObservationIgnored private let obtain: Obtain

    init(project: Project, url: URL, chapter: Int64?,
         obtain: @escaping Obtain = { try await BuiltinSoundStore.shared.obtain($0, for: $1) }) {
        self.obtain = obtain
        self.project = project
        self.url = url
        self.chapter = chapter
    }

    var canChange: Bool { loaded && !busy }

    /// 音轨是否还在以混音时间线为准，用户从那里删掉或撤销后，建议可以再次插入。
    func load() async {
        active = true
        loaded = false
        failure = nil
        guard let chapter else { return }
        let project = project
        do {
            let saved = try await SoundLibrary.shared.review(projectURL: url, chapterID: chapter)
            let clips = try await Task.detached { try project.mixClips(chapterId: chapter) }.value
            guard !Task.isCancelled else { return }
            let current = saved.reconciled(with: clips.map(SoundTrack.init))
            if current != saved {
                try await SoundLibrary.shared.saveReview(current, projectURL: url, chapterID: chapter)
            }
            review = current
            loaded = true
        } catch { if !Task.isCancelled { failure = CoreErrorText.message(error) } }
    }

    func analyze(_ plan: SoundAnalysis) async {
        guard canChange, plan.chapterID == chapter else { return }
        let project = project, old = review
        busy = true
        failure = nil
        defer { busy = false }
        do {
            let result = try await Task.detached {
                let (lines, duration) = try plan.read(project)
                let items = try SoundDirector.analyze(lines, consent: Set(lines.map(\.uid)), previous: old.items)
                var updated = old
                updated.merge(items, lines: lines, duration: duration, wholeChapter: plan.scope == .chapter)
                return updated
            }.value
            guard active, try project.editStatus().revision == plan.revision else { throw SoundError.stale }
            try await SoundLibrary.shared.saveReview(result, projectURL: url, chapterID: plan.chapterID)
            review = result
        } catch { failure = CoreErrorText.message(error) }
    }

    func update(_ item: SoundSuggestion, action: SoundReviewAction, insert: SoundInsert,
                generate: (String, Bool, Int64) -> Void) async {
        guard canChange, let chapter, let index = review.items.firstIndex(where: { $0.id == item.id }) else { return }
        busy = true
        failure = nil
        defer { busy = false }
        do {
            var result = review
            result.items[index] = item
            if case .save = action {} else { try item.validateAnchor(in: project, chapterID: chapter) }
            try await SoundLibrary.shared.saveReview(result, projectURL: url, chapterID: chapter)
            review = result
            guard active else { return }
            switch action {
            case .save: break
            case .insert(let choice): try await place(choice, at: index, chapter: chapter, insert: insert)
            case .generate:
                let current = try await SoundLibrary.shared.refresh(projectURL: url)
                guard item.canGenerate(in: current) else { throw SoundError.stale }
                generate(item.prompt, item.kind == "music", item.segmentID)
            }
        } catch { failure = CoreErrorText.message(error) }
    }

    /// 先写音轨，成功后才记录“已插入”。下载期间一直占着 busy；面板关了就不再插入，也不再写记录。
    private func place(_ choice: SoundChoice, at index: Int, chapter: Int64, insert: SoundInsert) async throws {
        let item = review.items[index]
        guard item.occurred, item.state == .accepted, item.trackID == nil else { throw SoundError.consent }
        let asset: SoundAsset
        switch choice {
        case .local(let own): asset = own
        case .builtin(let sound):
            fetching = item.id
            defer { fetching = nil }
            asset = try await obtain(sound, url)
            guard active else { return }
            try item.validateAnchor(in: project, chapterID: chapter)
        }
        let current = try await SoundLibrary.shared.verified(asset, projectURL: url)
        guard active else { return }
        guard let track = await insert(current, item.segmentID, item.gainOffset) else { return }
        var result = review
        result.items[index] = item.inserted(track: track, fingerprint: current.fingerprint)
        review = result
        try await SoundLibrary.shared.saveReview(result, projectURL: url, chapterID: chapter)
    }
}
