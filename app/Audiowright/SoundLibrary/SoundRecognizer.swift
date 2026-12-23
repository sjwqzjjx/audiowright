// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

/// 从一句叙述里找出此刻真实发生、听得见的声音事件。
///
/// 流程：归一化弯引号与繁简 → 遮住引号里的台词 → 遮住容易误判的词（特别、没多久、开门见山）
/// → 按标点和连词切成小句 → 在小句内找事件 → 只用同一小句、事件之前的词判断否定与假设。
/// 时间、习惯、条件和转述可以从前面的小句延续过来，遇到“这时、忽然”之类的词失效。
enum SoundRecognizer {
    struct Hit: Equatable {
        let event: String
        /// 归一化文本里事件所在小句中、事件之前的文字，用来取主语。
        let lead: String
        let tense: String
        var occurred: Bool { tense == SoundRecognizer.present }
    }

    static let present = "当前"
    static let quoted = "对白或疑问"

    static func recognize(_ text: String, dialogue: Bool = false) -> [Hit] {
        let normal = normalized(text)
        let spoken = maskQuotes(normal)
        var found: [Hit] = []
        for sentence in SoundClauses.sentences(maskWords(spoken)) {
            for hit in hits(in: sentence) {
                if let i = found.firstIndex(where: { $0.event == hit.event }) {
                    if hit.occurred && !found[i].occurred { found[i] = hit }
                } else {
                    found.append(hit)
                }
            }
        }
        // 台词里提到的声音不插入，但保留证据供核对。
        if spoken != normal {
            for hit in SoundClauses.sentences(maskWords(normal)).flatMap(hits)
                where !found.contains(where: { $0.event == hit.event }) {
                found.append(Hit(event: hit.event, lead: hit.lead, tense: quoted))
            }
        }
        return dialogue ? found.map { Hit(event: $0.event, lead: $0.lead, tense: quoted) } : found
    }

    private static func hits(in sentence: SoundClauses.Sentence) -> [Hit] {
        let whole = sentence.clauses.joined(separator: "，")
        var result: [Hit] = [], carried: String?
        for clause in sentence.clauses {
            if SoundWords.resets.matches(clause) { carried = nil }
            for (event, range) in SoundEvents.find(in: clause, sentence: whole) {
                let lead = String(clause[..<range.lowerBound])
                let tail = String(clause[range.upperBound...])
                let tense = SoundWords.block(lead: lead, event: String(clause[range]), tail: tail)
                    ?? carried ?? (sentence.question ? quoted : present)
                result.append(Hit(event: event, lead: lead, tense: tense))
            }
            carried = SoundWords.carry(clause) ?? carried
        }
        return result
    }

    static func normalized(_ text: String) -> String {
        let quotes: [Character: Character] = ["’": "'", "‘": "'", "ʼ": "'", "＇": "'"]
        let plain = String(text.map { quotes[$0] ?? $0 }).lowercased()
        return plain.applyingTransform(StringTransform("Hant-Hans"), reverse: false) ?? plain
    }

    /// 引号配不成对时宁可多遮：跨段台词只有开引号，直到句末都是台词。
    static func maskQuotes(_ text: String) -> String {
        let pairs: [Character: Character] = ["“": "”", "「": "」", "『": "』", "\"": "\""]
        var result = "", closing: Character?
        for ch in text {
            if let end = closing {
                if ch == end { closing = nil }
            } else if let end = pairs[ch] {
                closing = end
                // 台词自成小句，后面的叙述不受它前面的“说”影响。
                result.append("，“，")
            } else {
                result.append(ch)
            }
        }
        return result
    }

    private static func maskWords(_ text: String) -> String {
        SoundWords.harmless.replacing(text, with: "＿")
    }
}

/// 小句切分。英文的 and / but / when 等连词也断开，否定只管自己那一段。
enum SoundClauses {
    struct Sentence {
        let clauses: [String]
        let question: Bool
    }

    static func sentences(_ text: String) -> [Sentence] {
        var result: [Sentence] = [], current = ""
        func flush(_ question: Bool) {
            let clauses = split(current)
            if !clauses.isEmpty { result.append(Sentence(clauses: clauses, question: question)) }
            current = ""
        }
        for ch in titles.replacing(text, with: "$1") {
            switch ch {
            case "。", "！", "!", ".", "\n": flush(false)
            case "？", "?": flush(true)
            default: current.append(ch)
            }
        }
        flush(false)
        return result
    }

    /// Mr. Mrs. 里的句点不断句。
    private static let titles = SoundPattern(#"\b(mr|mrs|ms|dr|st|prof|capt|col|gen|sgt|rev)\."#)
    private static let joints = SoundPattern(#"[，,；;：:—…]|--|\b(?:and|but|then|when|while|until|whereupon)\b"#)

    private static func split(_ text: String) -> [String] {
        joints.replacing(text, with: "\u{1}").split(separator: "\u{1}")
            .map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
    }
}

/// 只编译一次的正则。写错表达式是编程错误，单元测试会立刻暴露。
struct SoundPattern: @unchecked Sendable {
    private let regex: NSRegularExpression

    init(_ pattern: String) {
        do { regex = try NSRegularExpression(pattern: pattern) }
        catch { preconditionFailure("音效规则无效：\(pattern)") }
    }

    func first(in text: String) -> Range<String.Index>? {
        regex.firstMatch(in: text, range: NSRange(text.startIndex..., in: text)).flatMap { Range($0.range, in: text) }
    }

    func matches(_ text: String) -> Bool { first(in: text) != nil }

    func replacing(_ text: String, with value: String) -> String {
        regex.stringByReplacingMatches(in: text, range: NSRange(text.startIndex..., in: text), withTemplate: value)
    }
}
