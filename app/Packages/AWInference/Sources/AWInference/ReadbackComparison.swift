// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

/// 保留逐句原始识别结果及对齐差异，供人工复核和后续整段对白对照。
public struct ReadbackComparison: Sendable, Equatable, Codable {
    public struct Issue: Sendable, Equatable, Codable {
        public enum Kind: String, Sendable, Codable {
            case omission = "漏读"
            case repetition = "重复"
            case substitution = "错读"
            case insertion = "多读"
        }

        public let kind: Kind
        public let expected: String
        public let heard: String
        public let number: Bool
        public let properName: String?
        /// 朗读稿中归一化后的单元位置。中文按字、英文按词、数值按一组计。
        public let offset: Int
    }

    public let spoken: String
    public let transcript: String
    public let issues: [Issue]
    public let edits: Int
    public let units: Int

    public init(spoken: String, transcript: String, properNames: [String] = []) {
        self.spoken = spoken
        self.transcript = transcript
        let source = Self.tokens(spoken)
        let heard = Self.tokens(transcript)
        units = source.count
        let alignment = Self.align(source.map(\.key), heard.map(\.key))
        edits = alignment.edits
        guard !alignment.runs.isEmpty else {
            issues = []
            return
        }
        let names = properNames.compactMap { name -> (String, [String])? in
            let keys = Self.tokens(name).map(\.key)
            return keys.isEmpty ? nil : (name, keys)
        }
        var named: [Int: String] = [:]
        let keys = source.map(\.key)
        for (name, match) in names.sorted(by: { $0.1.count > $1.1.count }) {
            for start in keys.indices where keys[start...].starts(with: match) {
                for index in start..<(start + match.count) where named[index] == nil { named[index] = name }
            }
        }
        issues = alignment.runs.map { left, right in
            let expected = source[left], actual = heard[right]
            let kind: Issue.Kind
            if actual.isEmpty {
                kind = .omission
            } else if expected.isEmpty {
                let extra = actual.map(\.key)
                let before = heard[..<right.lowerBound].suffix(extra.count).map(\.key)
                let after = heard[right.upperBound...].prefix(extra.count).map(\.key)
                kind = extra == before || extra == after ? .repetition : .insertion
            } else {
                kind = .substitution
            }
            var name = left.compactMap { named[$0] }.first
            if left.isEmpty && left.lowerBound > 0 && named[left.lowerBound - 1] == named[left.lowerBound] {
                name = named[left.lowerBound]
            }
            if kind == .repetition, let match = names.first(where: { $0.1 == actual.map(\.key) }) {
                name = match.0
            }
            return Issue(kind: kind, expected: Self.display(expected), heard: Self.display(actual),
                         number: expected.contains(where: \.number) || actual.contains(where: \.number),
                         properName: name, offset: left.lowerBound)
        }
    }
}

private extension ReadbackComparison {
    struct Token {
        let text: String
        let key: String
        let number: Bool
    }

    static func display(_ tokens: ArraySlice<Token>) -> String {
        tokens.map(\.text).joined(separator: tokens.first?.text.first?.isASCII == true ? " " : "")
    }

    /// 英文常见基数词，保留原词供差异展示。
    static let englishNumbers: [String: String] = {
        let formatter = NumberFormatter()
        formatter.locale = Locale(identifier: "en_US")
        formatter.numberStyle = .spellOut
        var words: [String: String] = [:]
        for number in 0...99 {
            if let word = formatter.string(from: NSNumber(value: number)) {
                words[word.replacingOccurrences(of: "-", with: " ")] = String(number)
            }
        }
        return words
    }()

    /// 忽略标点、空白、大小写和全半角。保留英文单词边界，避免把两词误拼成一词。
    static func tokens(_ text: String) -> [Token] {
        let normalized = text.folding(options: [.caseInsensitive, .widthInsensitive],
                                      locale: Locale(identifier: "en_US_POSIX"))
            .filter { $0 != "'" && $0 != "’" }
        var input = normalized[...]
        var result: [Token] = []
        let chineseDigits = "零〇一二两三四五六七八九十百千万亿"
        while let first = input.first {
            let value: String
            if first.isASCII && first.isLetter {
                let word = String(input.prefix { $0.isASCII && $0.isLetter })
                input.removeFirst(word.count)
                var phrase = word
                if let previous = result.last, previous.number,
                   englishNumbers[previous.text + " " + word] != nil {
                    phrase = previous.text + " " + word
                    result.removeLast()
                }
                let key = englishNumbers[phrase]
                result.append(Token(text: phrase, key: key ?? phrase, number: key != nil))
                continue
            } else if first.isASCII && first.isNumber {
                value = String(input.prefix { $0.isASCII && $0.isNumber })
            } else if chineseDigits.contains(first) {
                value = String(input.prefix { chineseDigits.contains($0) })
            } else {
                input.removeFirst()
                // 小数点、负号有发音，不能和句号等普通标点一同消掉。
                let digitFollows = input.first.map { $0.isNumber || chineseDigits.contains($0) } ?? false
                if first == ".", digitFollows, result.last?.number == true {
                    result.append(Token(text: ".", key: "点", number: true))
                } else if (first == "-" || first == "−" || first == "负"), digitFollows {
                    result.append(Token(text: String(first), key: "负", number: true))
                } else if first.isLetter || first.isNumber {
                    result.append(Token(text: String(first), key: String(first), number: first.isNumber))
                }
                continue
            }
            input.removeFirst(value.count)
            result.append(Token(text: value, key: numericKey(value), number: true))
        }
        return result
    }

    static func numericKey(_ text: String) -> String {
        if text.first?.isASCII == true { return text }
        // 年份、编号保留前导零，带量级的中文整数按数值比较。
        let digits = text.replacingOccurrences(of: "〇", with: "零").replacingOccurrences(of: "两", with: "二")
        if digits.allSatisfy({ "零一二三四五六七八九".contains($0) }) {
            return digits.compactMap(\.wholeNumberValue).map(String.init).joined()
        }
        let formatter = NumberFormatter()
        formatter.locale = Locale(identifier: "zh_CN")
        formatter.numberStyle = .spellOut
        guard let value = formatter.number(from: digits), formatter.string(from: value) == digits else { return text }
        return value.stringValue
    }

    /// 最小编辑距离。只存回溯方向和两行距离，连续差异合并成一个便于试听的片段。
    static func align(_ a: [String], _ b: [String]) -> (edits: Int, runs: [(Range<Int>, Range<Int>)]) {
        guard a != b else { return (0, []) }
        // 防御异常长的识别输出，避免分配无界矩阵。
        guard !a.isEmpty, !b.isEmpty, a.count <= 8_000_000 / b.count else {
            return (max(a.count, b.count), [(a.indices, b.indices)])
        }
        enum Step: UInt8 { case same, replace, delete, insert }
        var steps = [Step](repeating: .same, count: a.count * b.count)
        var previous = Array(0...b.count)
        var row = previous
        for i in a.indices {
            row[0] = i + 1
            for j in b.indices {
                let index = i * b.count + j
                if a[i] == b[j] {
                    row[j + 1] = previous[j]
                } else {
                    let best = min(previous[j], previous[j + 1], row[j])
                    row[j + 1] = best + 1
                    // 同成本时优先把紧邻的重复识别为多出的单元，不与相邻错读混作一次替换。
                    if best == row[j], j + 1 < b.count, b[j] == b[j + 1] {
                        steps[index] = .insert
                    } else {
                        steps[index] = best == previous[j] ? .replace : (best == previous[j + 1] ? .delete : .insert)
                    }
                }
            }
            swap(&row, &previous)
        }
        var i = a.count, j = b.count
        var endA = i, endB = j
        var runs: [(Range<Int>, Range<Int>)] = []
        func appendDifference() {
            if i != endA || j != endB { runs.append((i..<endA, j..<endB)) }
        }
        var last = Step.same
        while i > 0 || j > 0 {
            let step: Step = i == 0 ? .insert : (j == 0 ? .delete : steps[(i - 1) * b.count + j - 1])
            if step != last {
                appendDifference()
                endA = i
                endB = j
                last = step
            }
            switch step {
            case .same:
                i -= 1
                j -= 1
                endA = i
                endB = j
            case .replace:
                i -= 1
                j -= 1
            case .delete: i -= 1
            case .insert: j -= 1
            }
        }
        appendDifference()
        return (previous[b.count], runs.reversed())
    }
}
