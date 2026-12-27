// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore

/// 选角页里的一个角色：已经在书里的，或选角刚识别出、还没应用的。
enum CastEntry: Identifiable, Equatable {
    case role(CharacterInfo)
    case found(ReviewCharacter)

    /// 审核时已有角色的台词数还是应用前的，按这次识别到的补足。
    static func role(_ c: CharacterInfo, atLeast lines: UInt32) -> CastEntry {
        var c = c
        c.lineCount = max(c.lineCount, lines)
        return .role(c)
    }

    var id: String {
        switch self {
        case .role(let c): "role-\(c.id)"
        case .found(let c): "found-\(c.name)"
        }
    }

    var name: String {
        switch self {
        case .role(let c): c.name
        case .found(let c): c.displayName
        }
    }

    var lineCount: UInt32 {
        switch self {
        case .role(let c): c.lineCount
        case .found(let c): c.lineCount
        }
    }

    fileprivate var isNarrator: Bool {
        if case .role(let c) = self { return c.isNarrator }
        return false
    }

    fileprivate var aliases: [String] {
        switch self {
        case .role(let c): c.aliases
        case .found(let c): c.aliases
        }
    }
}

/// 本书角色库的筛选。
enum CastFilter: String, CaseIterable {
    case all, main, minor, shared

    var title: String {
        switch self {
        case .all: "全部"
        case .main: "主要"
        case .minor: "露面少"
        case .shared: "同名称呼"
        }
    }

    var help: String {
        switch self {
        case .all: "全书所有角色"
        case .main: "台词不少于 \(CastLibrary.regularLines) 句的角色"
        case .minor: "台词不到 \(CastLibrary.regularLines) 句的角色"
        case .shared: "“少年”“掌柜”这类几个人共用的称呼"
        }
    }
}

/// 全书角色：审核时连同刚识别出的新角色一起列。旁白最前，其余按台词多少排。
struct CastLibrary {
    /// 台词达到这么多句的算主要角色。
    static let regularLines = 10

    let entries: [CastEntry]
    private let sharedNames: Set<String>

    init(characters: [CharacterInfo], review: [ReviewCharacter] = []) {
        let fresh = review.filter { $0.existingId == nil }
        let drafted = Dictionary(review.compactMap { c in c.existingId.map { ($0, c.lineCount) } }, uniquingKeysWith: max)
        let all = characters.map { CastEntry.role($0, atLeast: drafted[$0.id] ?? 0) } + fresh.map(CastEntry.found)
        // 台词一样多的保持原来的顺序
        entries = all.enumerated().sorted { a, b in
            if a.element.isNarrator != b.element.isNarrator { return a.element.isNarrator }
            if a.element.lineCount != b.element.lineCount { return a.element.lineCount > b.element.lineCount }
            return a.offset < b.offset
        }.map(\.element)
        let repeated = Dictionary(all.map { ($0.name, 1) }, uniquingKeysWith: +).filter { $0.value > 1 }.keys
        sharedNames = Set(repeated).union(fresh.filter(TemporaryRoles.isTemporary).map(\.displayName))
    }

    func matching(_ filter: CastFilter, _ text: String = "") -> [CastEntry] {
        let key = text.trimmingCharacters(in: .whitespacesAndNewlines)
        return entries.filter { e in
            guard passes(e, filter) else { return false }
            return key.isEmpty || e.name.localizedCaseInsensitiveContains(key)
                || e.aliases.contains { $0.localizedCaseInsensitiveContains(key) }
        }
    }

    private func passes(_ e: CastEntry, _ filter: CastFilter) -> Bool {
        let shared = sharedNames.contains(e.name)
        let regular = e.isNarrator || e.lineCount >= Self.regularLines
        return switch filter {
        case .all: true
        case .main: !shared && regular
        case .minor: !shared && !regular
        case .shared: shared
        }
    }
}

/// 当前章里说过话的一个角色和他在本章的台词数。
struct ChapterRole: Identifiable, Equatable {
    let entry: CastEntry
    let lines: Int
    var id: String { entry.id }

    /// 本章台词多的在前。
    static func sorted(_ rows: [ChapterRole]) -> [ChapterRole] {
        rows.sorted { ($0.lines, $1.entry.id) > ($1.lines, $0.entry.id) }
    }

    /// 应用之后：按台词现在归谁来数。
    static func applied(_ counts: [Int64: Int], in store: (Int64) -> CharacterInfo?) -> [ChapterRole] {
        sorted(counts.compactMap { id, n in store(id).map { ChapterRole(entry: .role($0), lines: n) } })
    }

    /// 审核时：按草稿和人工纠正来数。`speakers` 是每句的审核角色名。
    /// `entry` 找到名字对应的角色；改名前后的名字算同一个人。
    static func drafted(_ speakers: some Sequence<String>, entry: (String) -> CastEntry?) -> [ChapterRole] {
        let names = Dictionary(speakers.map { ($0, 1) }, uniquingKeysWith: +)
        var rows: [String: ChapterRole] = [:]
        for (name, n) in names {
            guard let found = entry(name) else { continue }
            rows[found.id] = ChapterRole(entry: found, lines: n + (rows[found.id]?.lines ?? 0))
        }
        return sorted(Array(rows.values))
    }
}
