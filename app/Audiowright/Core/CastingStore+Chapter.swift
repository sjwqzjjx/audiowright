// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore

/// 选角页的“本章角色”。
extension CastingStore {
    /// 当前章说过话的角色。审核时按草稿和纠正数，其余时候按台词现在归谁数。
    var chapterRoles: [ChapterRole] {
        guard phase == .review, review != nil, let chapter = store.selectedChapterID, chapter == draftChapter else {
            return ChapterRole.applied(store.chapterSpeakers) { store.character($0) }
        }
        // “未知”的句子不在草稿里，纠正过的也要算上
        let here = corrections.isEmpty ? [] : Set(risks.filter { $0.chapterId == chapter }.flatMap(\.segmentIds))
        let fixed = corrections.filter { here.contains($0.key) || draftSpeakers[$0.key] != nil }
        return ChapterRole.drafted(draftSpeakers.merging(fixed) { $1 }.values, entry: entry)
    }

    private func entry(_ name: String) -> CastEntry? {
        if let c = sorted.character(name) {
            guard let role = store.character(c.existingId) else { return .found(c) }
            return .role(role, atLeast: c.lineCount)
        }
        if let c = added.first(where: { $0.name == name }) {
            return .found(ReviewCharacter(name: c.name, displayName: c.name, aliases: [], gender: c.gender, age: c.age,
                                          description: "你新增的", existingId: nil, lineCount: UInt32(addedLineCount(name)),
                                          sampleSegmentId: nil))
        }
        return store.characters.first { $0.name == name }.map(CastEntry.role)
    }
}
