// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore

/// “少年”“掌柜”这类称呼每场各算一个人。审核时折叠显示，并可一键让同名的合用一个角色。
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

    /// 角色库里：名字唯一的照常列，同名的归成一组（按首次出现的顺序）。
    static func grouped(_ characters: [CharacterInfo]) -> (single: [CharacterInfo], shared: [(name: String, members: [CharacterInfo])]) {
        let groups = Dictionary(grouping: characters, by: \.name)
        var seen = Set<String>()
        let shared = characters.compactMap { c -> (name: String, members: [CharacterInfo])? in
            guard let all = groups[c.name], all.count > 1, seen.insert(c.name).inserted else { return nil }
            return (c.name, all)
        }
        return (characters.filter { groups[$0.name]?.count == 1 }, shared)
    }
}
