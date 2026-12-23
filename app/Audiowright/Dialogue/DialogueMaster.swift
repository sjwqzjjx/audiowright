// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWInference
import Foundation

struct DialogueError: LocalizedError {
    let errorDescription: String?
    init(_ message: String) { errorDescription = message }
}

struct DialogueLine: Codable, Equatable, Sendable {
    var uid: String
    var version: Int64
    var text: String
    var role: String
    var voice: String
    var revision: UInt32
    var language: String
    var renderKey: String
    var parameters: [String: String]
}

struct DialogueMark: Codable, Sendable {
    let text: String
    var start: Int
    var end: Int
}

struct DialogueLimits: Codable, Sendable {
    var percent = 10.0
    var silence = -30.0
    var duration = 2.0
}

/// 一句被换过的来源。手动换的和跟随正文更新的，复查时不会退回原切片。
enum DialoguePatchKind: String, Codable, Sendable {
    case automatic, manual, version
}

/// 母带、对齐表与当前播放的时间线均为 48 kHz 单声道帧。原始句区间永远不随替换移动。
struct DialogueMaster: Sendable {
    static let rate = 48_000
    static let maximum = rate * 180
    let original: [Float]
    let source: [DialogueLine]
    let marks: [[DialogueMark]]
    let joins: [Int: Int]
    let cuts: [Int]
    let levels: [Double]
    let overlaps: Set<Int>
    private(set) var lines: [DialogueLine]
    private(set) var patches: [Int: [Float]] = [:]
    private(set) var kinds: [Int: DialoguePatchKind] = [:]
    /// 每句开头的停顿帧数。字幕从停顿之后算起。
    private(set) var leads: [Int]
    /// 导入母带换过的句子在末尾补的停顿帧数。
    private(set) var tails: [Int: Int] = [:]
    private(set) var flags: [Int: String] = [:]
    private(set) var transcripts: [String] = []
    private(set) var limits = DialogueLimits()

    static func defaultReason(_ lines: [DialogueLine], budgetMB: Int) -> String {
        if MemoryBudget.generationLimitMB(budgetMB) < 6656 { return "内存预算不足，整场使用逐句合成。" }
        if Set(lines.map(\.role)).count > 4 { return "超过四个角色，整场使用逐句合成。" }
        let langs = Set(lines.map { $0.language.lowercased().components(separatedBy: "-")[0] })
        if langs.count != 1 || !langs.isSubset(of: ["zh", "en", "chinese", "english"]) {
            return "语言暂不支持整场合成，使用逐句合成。"
        }
        return "使用正文的逐句成品。整场合成的对照只做过一次小样本，后半段字错率较高，暂不启用。"
    }

    /// 由正文的逐句成品拼成。`leads` 是每句之前的停顿帧数，与章节播放一致。
    static func assembled(_ lines: [DialogueLine], clips: [[Float]], leads: [Int] = []) throws -> Self {
        try validate(clips, count: lines.count, leads: leads)
        var pcm = [Float](), joins = [Int: Int]()
        for (i, clip) in clips.enumerated() {
            if i > 0 { joins[i] = pcm.count }
            pcm += [Float](repeating: 0, count: leads.isEmpty ? 0 : leads[i]) + clip
        }
        var result = try Self(lines: lines, pcm: pcm, marks: [], joins: joins)
        if !leads.isEmpty { result.leads = leads }
        return result
    }

    /// 逐句拼成的母带没有字级对齐表，切点就是句子边界。
    var isAssembled: Bool { marks.isEmpty }

    static func validate(_ clips: [[Float]], count: Int, leads: [Int] = []) throws {
        guard (1...120).contains(count), count == clips.count,
              leads.isEmpty || (leads.count == count && leads.allSatisfy { (0...maximum).contains($0) }),
              clips.allSatisfy({ !$0.isEmpty && $0.count <= maximum && $0.allSatisfy(\.isFinite) }),
              clips.reduce(leads.reduce(0, +), { $0 + $1.count }) <= maximum else {
            throw DialogueError("请选取不超过 120 句、三分钟的有效音频。")
        }
    }

    init(lines: [DialogueLine], pcm: [Float], marks: [[DialogueMark]], joins: [Int: Int] = [:]) throws {
        try Self.validate([pcm], count: 1)
        guard (1...120).contains(lines.count), Set(lines.map(\.uid)).count == lines.count,
              joins.keys.allSatisfy({ $0 > 0 && $0 < lines.count }),
              marks.count == lines.count || (marks.isEmpty && joins.count == lines.count - 1) else {
            throw DialogueError("句子或对齐表不完整。")
        }
        func normalized(_ text: String) -> String {
            text.lowercased().filter { $0.isLetter || $0.isNumber }
        }
        var previous = 0
        for (i, group) in marks.enumerated() {
            guard !group.isEmpty, normalized(group.map(\.text).joined()) == normalized(lines[i].text) else {
                throw DialogueError("对齐表与第 \(i+1) 句文字不一致。")
            }
            for mark in group {
                guard previous <= mark.start, mark.start <= mark.end, mark.end <= pcm.count else {
                    throw DialogueError("字时间戳倒序或越界。")
                }
                previous = mark.start
            }
        }
        let total = pcm.reduce(0.0) { $0 + Double($1) * Double($1) } / Double(pcm.count)
        guard total > 0 else { throw DialogueError("母带没有声音。") }
        var cuts = [0], levels: [Double] = [], overlaps = Set<Int>()
        for i in 1..<lines.count {
            let last = cuts[i-1]
            let cut: Int
            if let join = joins[i] {
                cut = join
            } else {
                let left = marks[i-1].last!.end, right = marks[i][0].start
                if left > right { overlaps.insert(i) }
                cut = try Self.snap((left + right) / 2, pcm, after: last)
            }
            guard cut > last, cut < pcm.count else { throw DialogueError("切点倒序或越界。") }
            cuts.append(cut)
            let energy = Self.energy(pcm, at: cut)
            levels.append(10 * log10(max(1e-12, energy / total)))
        }
        self.lines = lines
        source = lines
        original = pcm
        self.marks = marks
        self.joins = joins
        self.cuts = cuts + [pcm.count]
        self.levels = levels
        leads = [Int](repeating: 0, count: lines.count)
        self.overlaps = overlaps
    }

    private static func energy(_ pcm: [Float], at frame: Int) -> Double {
        let window = pcm[max(0, frame-480)..<min(pcm.count, frame+480)]
        return window.reduce(0.0) { $0 + Double($1) * Double($1) } / Double(window.count)
    }

    /// 以相邻字间的中点为准，±120 ms，每毫秒比较一个 20 ms 窗。能量相同时优先原边界。
    private static func snap(_ center: Int, _ pcm: [Float], after: Int) throws -> Int {
        var best: Int?, minimum = Double.infinity
        for frame in stride(from: center-5760, through: center+5760, by: 48)
            where frame > after && frame >= 480 && frame <= pcm.count-480 {
            let value = energy(pcm, at: frame)
            if value < minimum || (value == minimum && abs(frame-center) < abs((best ?? frame)-center)) {
                minimum = value
                best = frame
            }
        }
        guard let best else { throw DialogueError("找不到连续切点，请使用逐句合成。") }
        return best
    }

    var review: Set<Int> { Set(flags.keys) }
    func range(_ i: Int) -> Range<Int> { cuts[i]..<cuts[i+1] }

    var timeline: [Int] {
        var result = [0]
        for i in lines.indices { result.append(result[i] + (patches[i]?.count ?? range(i).count)) }
        return result
    }

    var samples: [Float] {
        var result = [Float]()
        for i in lines.indices {
            if let clip = patches[i] { result += clip } else { result += original[range(i)] }
        }
        return result
    }

    func index(at frame: Int) -> Int? {
        let t = timeline
        return lines.indices.first { (t[$0]..<t[$0+1]).contains(frame) }
    }

    var subtitles: String {
        func time(_ frame: Int) -> String {
            let ms = frame / 48
            return String(format: "%02d:%02d:%02d,%03d", ms/3600000, ms/60000%60, ms/1000%60, ms%1000)
        }
        let t = timeline
        return lines.indices.map { i in
            "\(i+1)\n\(time(t[i] + leads[i])) --> \(time(t[i+1]))\n\(lines[i].text)\n"
        }.joined(separator: "\n")
    }

    /// 质检要听的声音。逐句母带和换过的句子听当前版本，其余听导入母带的原切片。
    func reviewSamples(_ i: Int) -> [Float] {
        if let clip = patches[i], isAssembled || kinds[i] != .automatic { return clip }
        return Array(original[range(i)])
    }

    /// 逐句母带的成品就是正文缓存，换成同一段没有意义，所以只标出问题，由用户重新合成。
    /// 导入的整段母带才用正文成品替换不合格的切片，时长也以同句的正文成品为准。
    mutating func check(_ heard: [String], limits: DialogueLimits, fallback: [[Float]], leads: [Int] = []) throws {
        try Self.validate(fallback, count: lines.count, leads: leads)
        guard heard.count == lines.count else { throw DialogueError("回听结果不完整。") }
        var next = self
        next.transcripts = heard
        next.limits = limits
        for i in lines.indices {
            var failures = misread(i, heard[i], limits)
            if isAssembled || (kinds[i] ?? .automatic) != .automatic {
                next.flags[i] = failures.isEmpty ? nil : failures.joined(separator: "、")
                continue
            }
            let ratio = Double(range(i).count) / Double(fallback[i].count)
            if max(ratio, 1/ratio) >= limits.duration { failures.append("时长异常") }
            for boundary in [i, i+1] where boundary > 0 && boundary < lines.count {
                if overlaps.contains(boundary) { failures.append("抢话") }
                if levels[boundary-1] > limits.silence { failures.append("切点有声") }
            }
            if failures.isEmpty {
                next.clear(i)
            } else {
                next.replace(i, with: fallback, leads: leads, kind: .automatic)
                next.flags[i] = failures.joined(separator: "、") + "，已换用正文成品"
            }
        }
        try next.validateLength()
        self = next
    }

    /// 内容和句间停顿都与正文一致才能导出。
    func isCurrent(_ current: [DialogueLine], leads gaps: [Int]) -> Bool {
        current == lines && lines.indices.allSatisfy { pauseIsCurrent($0, gaps) }
    }

    /// 导入母带里没换过的句子保留录音自己的停顿，其余跟随正文。
    private func pauseIsCurrent(_ i: Int, _ gaps: [Int]) -> Bool {
        guard !gaps.isEmpty, isAssembled || patches[i] != nil else { return true }
        let (head, tail) = pause(i, gaps)
        return leads[i] == head && (isAssembled || tails[i, default: tail] == tail)
    }

    /// 导入母带的切点落在停顿中间，前后各补一半，避免停顿重复。
    private func pause(_ i: Int, _ gaps: [Int]) -> (head: Int, tail: Int) {
        let before = gaps.isEmpty ? 0 : gaps[i], after = gaps.indices.contains(i+1) ? gaps[i+1] : 0
        return isAssembled ? (before, 0) : (before / 2, after / 2)
    }

    private func misread(_ i: Int, _ heard: String, _ limits: DialogueLimits) -> [String] {
        let diff = ReadbackComparison(spoken: lines[i].text, transcript: heard)
        let percent = Double(diff.edits) * 100 / Double(max(1, diff.units))
        return percent > limits.percent ? ["错读 \(Int(percent.rounded()))%"] : []
    }

    /// 句子版本变了就换成新的正文成品，旧文字的回听结果一并作废。
    mutating func sync(_ current: [DialogueLine], clips: [[Float]], leads: [Int] = [], force: Int? = nil) throws {
        guard current.map(\.uid) == lines.map(\.uid) else { throw DialogueError("句锚点已变，请重建母带。") }
        try Self.validate(clips, count: current.count, leads: leads)
        var next = self
        for i in current.indices where current[i] != lines[i] || force == i {
            next.lines[i] = current[i]
            next.replace(i, with: clips, leads: leads, kind: force == i ? .manual : .version)
            next.flags[i] = force == i ? "手动替换" : "版本变更"
            if next.transcripts.indices.contains(i) { next.transcripts[i] = "" }
        }
        // 只改停顿时声音不变，不需要复听。
        for i in current.indices where !next.pauseIsCurrent(i, leads) {
            next.replace(i, with: clips, leads: leads, kind: next.kinds[i] ?? .version)
        }
        try next.validateLength()
        self = next
    }

    /// 用户听过并认可这一句。换过的声音保留，只去掉标记。
    mutating func acknowledge(_ i: Int) { flags[i] = nil }

    private mutating func clear(_ i: Int) {
        patches[i] = nil
        kinds[i] = nil
        tails[i] = nil
        flags[i] = nil
        leads[i] = 0
    }

    private mutating func replace(_ i: Int, with clips: [[Float]], leads gaps: [Int], kind: DialoguePatchKind) {
        let (head, tail) = pause(i, gaps)
        patches[i] = [Float](repeating: 0, count: head) + clips[i] + [Float](repeating: 0, count: tail)
        leads[i] = head
        tails[i] = tail
        kinds[i] = kind
    }

    private func validateLength() throws {
        guard timeline.last! <= Self.maximum else { throw DialogueError("替换后超过三分钟，请缩小范围。") }
    }

    mutating func restore(lines: [DialogueLine], patches: [Int: [Float]], flags: [Int: String],
                          heard: [String], limits: DialogueLimits, leads: [Int]? = nil,
                          kinds: [Int: DialoguePatchKind]? = nil, tails: [Int: Int]? = nil) throws {
        guard lines.map(\.uid) == source.map(\.uid), patches.keys.allSatisfy(lines.indices.contains),
              flags.keys.allSatisfy(lines.indices.contains),
              leads.map({ $0.count == lines.count && $0.allSatisfy { $0 >= 0 } }) ?? true, heard.isEmpty || heard.count == lines.count,
              lines.indices.allSatisfy({ lines[$0] == source[$0] || patches[$0] != nil }) else {
            throw DialogueError("对白修订损坏。")
        }
        self.lines = lines
        self.patches = patches
        self.flags = flags
        self.leads = leads ?? self.leads
        self.tails = tails ?? [:]
        // 旧历史没有来源字段，从当时的标记还原。
        self.kinds = kinds ?? Dictionary(uniqueKeysWithValues: patches.keys.map { i in
            (i, flags[i] == "手动替换" ? .manual : (flags[i] == "版本变更" ? .version : .automatic))
        })
        transcripts = heard
        self.limits = limits
        try validateLength()
    }
}
