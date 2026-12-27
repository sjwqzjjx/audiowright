// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore

/// 选角审核里的角色名：核心用 `name` 作内部键（局部称谓带“〔章-批〕”后缀，例如“师父〔12-3〕”），
/// 界面一律显示 `displayName`；拒绝、合并、纠正等决定仍传内部键。
struct ReviewNames {
    private let display: [String: String]
    /// 工程里已有的永久角色（审核角色里带 existingId 的）。
    private let existing: Set<String>
    /// 章 ID → 界面上的章序号（从 1 数）。没有章节表时按内部章号显示。
    private let chapterNumbers: [Int64: Int]

    init(_ characters: [ReviewCharacter], chapters: [ChapterInfo] = []) {
        display = Dictionary(characters.map { ($0.name, $0.displayName) }, uniquingKeysWith: { a, _ in a })
        existing = Set(characters.filter { $0.existingId != nil }.map(\.name))
        chapterNumbers = Dictionary(chapters.enumerated().map { ($1.id, $0 + 1) }, uniquingKeysWith: { a, _ in a })
    }

    /// 界面显示的名字；不在审核角色里的（已有角色、旁白）原样显示。
    func callAsFunction(_ name: String) -> String { display[name] ?? Self.plain(name) }

    /// 去掉内部键的“〔章-批〕”后缀。
    static func plain(_ key: String) -> String {
        numbers(key) == nil ? key : String(key[..<key.lastIndex(of: "〔")!])
    }

    /// 合并建议的说明。两边显示名相同时（局部称谓并进同名角色）标出章节与批次，避免两行文字一样。
    func merge(_ suggestion: MergeSuggestion) -> String {
        let from = self(suggestion.from), into = self(suggestion.into)
        guard from == into, suggestion.from != suggestion.into else { return "把“\(from)”并进“\(into)”" }
        let source = place(suggestion.from).map { "\($0)的“\(from)”" } ?? "局部称谓“\(from)”"
        if let target = place(suggestion.into) { return "\(source)并进\(target)的“\(into)”" }
        let kind = existing.contains(suggestion.into) || display[suggestion.into] == nil ? "已有角色" : "同名角色"
        return "\(source)并进\(kind)“\(into)”"
    }

    /// 从内部键“名〔章-批〕”解析出“第 N 章第 M 批”；批次在核心里从 0 数，界面从 1 数。
    func place(_ key: String) -> String? {
        guard let (chapter, batch) = Self.numbers(key) else { return nil }
        let number = chapterNumbers[chapter].map { Int64($0) } ?? chapter
        return "第 \(number) 章第 \(batch + 1) 批"
    }

    private static func numbers(_ key: String) -> (chapter: Int64, batch: Int)? {
        guard key.hasSuffix("〕"), let open = key.lastIndex(of: "〔") else { return nil }
        let inner = key[key.index(after: open)..<key.index(before: key.endIndex)]
        let parts = inner.split(separator: "-")
        guard parts.count == 2, let chapter = Int64(parts[0]), let batch = Int(parts[1]), batch >= 0 else { return nil }
        return (chapter, batch)
    }
}
