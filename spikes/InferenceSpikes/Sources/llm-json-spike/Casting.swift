// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

// MARK: - 模型输出（与 scripts/fixtures/casting/schema.json 一致）

struct CastingResult: Decodable {
    struct Segment: Decodable {
        let index: Int
        let kind: String
        let speaker: String?
        let emotion: String
        let confidence: Double
    }

    struct Character: Decodable {
        let name: String
        let aliases: [String]
        let gender: String
        let age_hint: String
    }

    let segments: [Segment]
    let characters: [Character]
}

// MARK: - 人工标注

struct Gold: Decodable {
    struct Segment: Decodable {
        let index: Int
        let kind: String
        let speaker: String?
    }

    struct Character: Decodable {
        let name: String
        let aliases: [String]?
    }

    let segments: [Segment]
    let characters: [Character]
}

struct Fixture {
    let id: String
    let lines: [String]
    let gold: Gold
}

func loadFixtures(_ dir: URL) throws -> [Fixture] {
    let txts = try FileManager.default.contentsOfDirectory(at: dir, includingPropertiesForKeys: nil)
        .filter { $0.pathExtension == "txt" }
        .sorted { $0.lastPathComponent < $1.lastPathComponent }
    return try txts.map { url in
        let lines = try String(contentsOf: url, encoding: .utf8)
            .split(separator: "\n", omittingEmptySubsequences: true)
            .map { $0.trimmingCharacters(in: .whitespaces) }
            .filter { !$0.isEmpty }
        let goldURL = url.deletingPathExtension().appendingPathExtension("gold.json")
        let gold = try JSONDecoder().decode(Gold.self, from: Data(contentsOf: goldURL))
        return Fixture(id: url.deletingPathExtension().lastPathComponent, lines: lines, gold: gold)
    }
}

func buildPrompt(template: String, lines: [String]) -> String {
    let numbered = lines.enumerated().map { "[\($0.offset)] \($0.element)" }.joined(separator: "\n")
    return template
        .replacingOccurrences(of: "{{COUNT}}", with: "\(lines.count)")
        .replacingOccurrences(of: "{{LAST}}", with: "\(lines.count - 1)")
        .replacingOccurrences(of: "{{LINES}}", with: numbered)
}

// MARK: - 三层校验：能解析 → 字段和枚举合法 → 句数一致

enum Validation {
    static let kinds: Set = ["narration", "dialogue"]
    static let emotions: Set = ["neutral", "happy", "sad", "angry", "fear", "surprise", "tender", "serious"]
    static let genders: Set = ["male", "female", "unknown"]
    static let ages: Set = ["child", "young", "adult", "elder", "unknown"]

    /// 去掉空的思考块和 Markdown 代码围栏，取第一个 { 到最后一个 } 之间的内容。
    /// 这是 App 里也会做的确定性清理，不算“修复”模型输出。
    static func extractJSON(_ raw: String) -> String {
        let noThink = raw.replacingOccurrences(
            of: #"<think>[\s\S]*?</think>"#, with: "", options: .regularExpression)
        guard let start = noThink.firstIndex(of: "{"), let end = noThink.lastIndex(of: "}") else {
            return noThink
        }
        return String(noThink[start...end])
    }

    /// 返回 nil 表示合法，否则返回给模型看的错误说明。
    static func check(_ raw: String, expectedCount: Int) -> (CastingResult?, String?) {
        let result: CastingResult
        do {
            result = try JSONDecoder().decode(CastingResult.self, from: Data(extractJSON(raw).utf8))
        } catch {
            return (nil, "JSON 无法解析或缺少字段：\(error)")
        }
        if let problem = fieldProblem(result) { return (result, problem) }
        if result.segments.count != expectedCount {
            return (result, "segments 有 \(result.segments.count) 项，应该恰好 \(expectedCount) 项")
        }
        return (result, nil)
    }

    private static func fieldProblem(_ r: CastingResult) -> String? {
        for (i, s) in r.segments.enumerated() {
            if s.index != i { return "第 \(i) 项的 index 是 \(s.index)，应为 \(i)" }
            if !kinds.contains(s.kind) { return "第 \(i) 项 kind 不合法：\(s.kind)" }
            if !emotions.contains(s.emotion) { return "第 \(i) 项 emotion 不合法：\(s.emotion)" }
            if !(0...1).contains(s.confidence) { return "第 \(i) 项 confidence 超出 0–1" }
            if s.kind == "narration", s.speaker != nil { return "第 \(i) 项是旁白，speaker 应为 null" }
        }
        for c in r.characters {
            if !genders.contains(c.gender) { return "角色 \(c.name) 的 gender 不合法：\(c.gender)" }
            if !ages.contains(c.age_hint) { return "角色 \(c.name) 的 age_hint 不合法：\(c.age_hint)" }
        }
        return nil
    }
}

// MARK: - 说话人准确率（只算 gold 里的对话句）

func speakerMatches(predicted: String?, gold: String, fixture: Gold, result: CastingResult) -> Bool {
    guard let predicted = predicted?.trimmingCharacters(in: .whitespaces), !predicted.isEmpty else {
        return false
    }
    // gold 角色的全部称呼
    var goldNames: Set = [gold]
    if let c = fixture.characters.first(where: { $0.name == gold }) {
        goldNames.formUnion(c.aliases ?? [])
    }
    if goldNames.contains(predicted) { return true }
    // 模型自己把 predicted 列为某角色的名字/别名，而那个角色的称呼里包含 gold 的任一称呼
    let modelNames = result.characters
        .filter { $0.name == predicted || $0.aliases.contains(predicted) }
        .flatMap { [$0.name] + $0.aliases }
    return !goldNames.isDisjoint(with: modelNames)
}

func speakerHits(_ result: CastingResult, gold: Gold) -> (hits: Int, total: Int) {
    let dialogue = gold.segments.filter { $0.kind == "dialogue" && $0.speaker != nil }
    let hits = dialogue.filter { g in
        guard g.index < result.segments.count else { return false }
        return speakerMatches(predicted: result.segments[g.index].speaker, gold: g.speaker!, fixture: gold, result: result)
    }.count
    return (hits, dialogue.count)
}
