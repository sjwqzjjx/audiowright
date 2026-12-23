// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

/// 点击确认时冻结范围、工程修订和项目身份，分析不沿用选角授权。
struct SoundAnalysis: Identifiable, Sendable {
    enum Scope: String, CaseIterable, Sendable {
        case sentence = "选句", scene = "所在场景", chapter = "本章"
    }

    let id = UUID()
    let chapterID: Int64
    let title: String
    let scope: Scope
    let selected: Int64?
    let revision: Int64
    let estimatedSeconds: Double

    func read(_ project: Project) throws -> ([SoundLine], Double) {
        guard try project.editStatus().revision == revision else { throw SoundError.stale }
        let segments: [SegmentInfo]
        switch scope {
        case .sentence:
            guard let selected else { throw SoundError.consent }
            segments = [try project.segment(id: selected)]
        case .chapter:
            segments = try project.segments(chapterId: chapterID, offset: 0, limit: UInt32.max)
        case .scene:
            guard let selected else { throw SoundError.consent }
            let anchor = try project.segment(id: selected)
            guard anchor.chapterId == chapterID else { throw SoundError.stale }
            let starts = try project.scenes(chapterId: chapterID).compactMap(\.start).map {
                try project.segment(id: $0).idx
            }.sorted()
            guard let first = starts.last(where: { $0 <= anchor.idx }) else { throw SoundError.consent }
            let end = starts.first(where: { $0 > anchor.idx }) ?? UInt32.max
            // 按页游标取句，不假定删除或插入后的 idx 连续。
            var page: [SegmentInfo] = []
            var offset: UInt32 = 0
            while true {
                try Task.checkCancellation()
                let next = try project.segments(chapterId: chapterID, offset: offset, limit: 256)
                page += next.filter { $0.idx >= first && $0.idx < end }
                guard next.count == 256, let last = next.last, last.idx < end else { break }
                offset += 256
            }
            segments = page
        }
        var lines: [SoundLine] = []
        for segment in segments where segment.kind == .narration || segment.kind == .dialogue {
            try Task.checkCancellation()
            guard segment.chapterId == chapterID else { throw SoundError.stale }
            let uid = try project.textIdentity(id: segment.id).uid
            lines.append(SoundLine(segmentID: segment.id, uid: uid, text: segment.textRaw, dialogue: segment.kind == .dialogue))
        }
        guard try project.editStatus().revision == revision else { throw SoundError.stale }
        guard !lines.isEmpty else { throw SoundError.consent }
        let estimate = lines.reduce(0.0) { $0 + max(0.5, Double($1.text.count) / 4.5) }
        return (lines, scope == .chapter && estimatedSeconds > 0 ? estimatedSeconds : estimate)
    }
}

extension SoundTrack {
    init(_ clip: MixClip) {
        self.init(id: clip.id, segmentID: clip.first, kind: clip.settings.kind, fingerprint: clip.settings.fingerprint)
    }
}

extension SoundSuggestion {
    func validateAnchor(in project: Project, chapterID: Int64) throws {
        let current = try project.segment(id: segmentID)
        guard current.chapterId == chapterID, current.textRaw == evidence,
              try project.textIdentity(id: segmentID).uid == uid else { throw SoundError.stale }
    }
}
