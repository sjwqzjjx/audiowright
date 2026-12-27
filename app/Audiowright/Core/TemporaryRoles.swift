// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore

/// “少年”“掌柜”这类称呼每场各算一个人。审核时可一键让同名的合用一个角色。
enum TemporaryRoles {
    static func isTemporary(_ c: ReviewCharacter) -> Bool { c.existingId == nil && c.name != c.displayName }

    /// 同名称呼全部并进台词最多的那一个。
    static func merges(_ characters: [ReviewCharacter]) -> Set<MergeSuggestion> {
        let groups = Dictionary(grouping: characters.filter(isTemporary), by: \.displayName)
        return Set(groups.values.flatMap { group -> [MergeSuggestion] in
            guard let keep = group.max(by: { ($0.lineCount, $1.name) < ($1.lineCount, $0.name) }) else { return [] }
            return group.filter { $0.name != keep.name }.map { MergeSuggestion(from: $0.name, into: keep.name) }
        })
    }
}

/// 审核结果的索引，只在读到新结果时算一次。
struct ReviewRows {
    let names: ReviewNames
    let byName: [String: ReviewCharacter]
    /// 只属于一个角色的别名（草稿里可能还是改名前或合并前的名字）。
    private let byAlias: [String: ReviewCharacter]
    /// 同名称呼合用一个角色时的合并。
    let shared: Set<MergeSuggestion>

    init(_ review: CastingReview?, chapters: [ChapterInfo]) {
        let all = review?.characters ?? []
        names = ReviewNames(all, chapters: chapters)
        byName = Dictionary(all.map { ($0.name, $0) }, uniquingKeysWith: { a, _ in a })
        let aliases = all.flatMap { c in Set(c.aliases).map { ($0, Optional(c)) } }
        byAlias = Dictionary(aliases, uniquingKeysWith: { _, _ in nil }).compactMapValues { $0 }
        shared = TemporaryRoles.merges(all)
    }

    func character(_ name: String) -> ReviewCharacter? { byName[name] ?? byAlias[name] }
}
