// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

struct SoundLine: Sendable {
    let segmentID: Int64
    let uid: String
    let text: String
    let dialogue: Bool
}

struct SoundSuggestion: Codable, Hashable, Identifiable, Sendable {
    enum State: String, Codable, Sendable {
        case pending = "待确认", accepted = "已采纳", rejected = "已拒绝", muted = "已静音"
    }

    var id: String { uid + ":" + event }
    let uid: String
    let segmentID: Int64
    let evidence: String
    let subject: String
    let event: String
    let tense: String
    let occurred: Bool
    let kind: String
    var prompt: String
    /// 插入音量，见 `gainOffset`。
    var intensity = Self.neutral
    var state: State = .pending
    var reason = ""
    var preferredID: String?
    var insertedFingerprint: String?
    /// 已插入的音轨。音轨被移除后清空。
    var trackID: Int64?
    var manuallyRemoved = false
    var masksDialogue = false
    var errorMS: Int?

    static let neutral = 0.35
    static let intensities = 0.0...0.95

    /// 相对素材默认音量的整数分贝，-7 到 +12，默认 0。
    var gainOffset: Double { ((intensity - Self.neutral) * 20).rounded() }

    func inserted(track: Int64, fingerprint: String) -> SoundSuggestion {
        var next = self
        next.trackID = track
        next.insertedFingerprint = fingerprint
        next.manuallyRemoved = false
        return next
    }

    func matches(in library: [SoundAsset]) -> [SoundAsset] {
        library.filter { $0.kind == kind && $0.isUsable &&
            ($0.matches(event) || $0.id == preferredID || (!prompt.isEmpty && $0.matches(prompt))) }
    }

    /// 自动选用的素材：用户指定的 → 用户自己的 → 内置素材库 → 程序合成的预设。
    func choice(in assets: [SoundAsset], library: BuiltinSounds = .shared) -> SoundChoice? {
        if let preferredID {
            if let own = assets.first(where: { $0.id == preferredID && $0.kind == kind && $0.isUsable }) { return .local(own) }
            if let sound = library[preferredID], sound.kind == kind { return .builtin(sound) }
        }
        let found = matches(in: assets)
        if let own = found.first(where: { !SoundPreset.isBuiltin($0.id) && !BuiltinSound.isBuiltin($0.id) }) { return .local(own) }
        if let sound = library.matches(event: event, kind: kind).first {
            return assets.first { $0.isUsable && SoundReference($0) == sound.reference }.map(SoundChoice.local) ?? .builtin(sound)
        }
        return found.first.map(SoundChoice.local)
    }

    /// 重新分析时保留用户的决定。原文没变就整条沿用，变了只留下可复用的选择。
    func keeping(_ old: SoundSuggestion, segmentID: Int64) -> SoundSuggestion {
        if old.evidence == evidence && old.occurred == occurred && old.segmentID == segmentID { return old }
        var next = self
        next.prompt = old.prompt
        next.intensity = old.intensity
        next.preferredID = old.preferredID
        // 音轨还在时间线上，改了原文也不该再插一条。
        next.trackID = old.trackID
        next.insertedFingerprint = old.insertedFingerprint
        if old.trackID != nil { next.state = old.state }
        if old.state == .rejected || old.state == .muted {
            next.state = old.state
            next.reason = old.reason
        }
        return next
    }

    func canGenerate(in library: [SoundAsset]) -> Bool {
        occurred && state == .accepted && !prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && matches(in: library).isEmpty
    }
}

/// 建议选用的素材：已经在项目里，或者在内置素材库里、用时再下载。
enum SoundChoice: Equatable {
    case local(SoundAsset), builtin(BuiltinSound)

    var id: String {
        switch self {
        case .local(let asset): asset.id
        case .builtin(let sound): sound.assetID
        }
    }
    var name: String {
        switch self {
        case .local(let asset): asset.name
        case .builtin(let sound): sound.name
        }
    }
}

/// 混音时间线上的一条音轨，只取核对插入状态要用的部分。
struct SoundTrack: Equatable, Sendable {
    let id: Int64
    let segmentID: Int64?
    let kind: String
    let fingerprint: String
}

struct SoundReview: Codable, Equatable, Sendable {
    var items: [SoundSuggestion] = []
    // 按稳定句子身份去重，同一场复查不重复累计时长。
    var seconds: [String: Double] = [:]

    var deletionsPerTenMinutes: Double {
        let duration = seconds.values.reduce(0, +)
        return duration > 0 ? Double(items.filter(\.manuallyRemoved).count) * 600 / duration : 0
    }

    var repeats: Int {
        let used = items.filter { !$0.manuallyRemoved }.compactMap(\.insertedFingerprint)
        return used.count - Set(used).count
    }

    var meanErrorMS: Double? {
        let values = items.compactMap(\.errorMS).map { abs(Double($0)) }
        return values.isEmpty ? nil : values.reduce(0, +) / Double(values.count)
    }

    /// 以混音时间线为准更新插入状态。旧记录没有音轨 id，按同一句的同类音轨认领。
    func reconciled(with tracks: [SoundTrack]) -> SoundReview {
        var next = self, claimed = Set(items.compactMap(\.trackID))
        next.items = items.map { item in
            if let id = item.trackID {
                guard !tracks.contains(where: { $0.id == id }) else { return item }
                var removed = item
                removed.trackID = nil
                removed.manuallyRemoved = true
                return removed
            }
            guard item.state == .accepted, let track = tracks.first(where: {
                $0.segmentID == item.segmentID && $0.kind == item.kind && !claimed.contains($0.id)
            }) else { return item }
            claimed.insert(track.id)
            return item.inserted(track: track.id, fingerprint: track.fingerprint)
        }
        return next
    }

    /// 分析整章时顺带清掉已经删除或合并的句子。
    mutating func merge(_ results: [SoundSuggestion], lines: [SoundLine], duration: Double, wholeChapter: Bool = false) {
        let ids = Set(lines.map(\.uid))
        items.removeAll { wholeChapter || ids.contains($0.uid) }
        if wholeChapter { seconds = [:] }
        items.append(contentsOf: results)
        let weight = Double(lines.reduce(0) { $0 + max(1, $1.text.count) })
        for line in lines { seconds[line.uid] = duration * Double(max(1, line.text.count)) / weight }
    }
}

enum SoundDirector {
    /// 每种事件的素材类别和默认声音描述。
    private static let catalog: [String: (kind: String, prompt: String)] = [
        "敲门": ("sfx", "木门上两声短促的敲击"),
        "开门": ("sfx", "门闩轻响，木门缓缓推开"),
        "关门": ("sfx", "门扇合拢，轻轻落锁"),
        "玻璃": ("sfx", "玻璃碎裂，细小碎片落地"),
        "雨声": ("ambience", "屋檐下绵密的雨声，远处水滴落下"),
        "脚步": ("sfx", "脚步由远及近"),
        "雷声": ("sfx", "远方一声低沉的雷鸣"),
        "紧张": ("music", "情绪骤变，低沉克制的紧张配乐"),
        "舒缓": ("music", "紧张消退，温和舒缓的弦乐过渡")
    ]

    /// 事件 → 素材类别。
    static var kinds: [String: String] { catalog.mapValues(\.kind) }

    static func analyze(_ lines: [SoundLine], consent: Set<String>,
                        previous: [SoundSuggestion]) throws -> [SoundSuggestion] {
        guard !lines.isEmpty, consent == Set(lines.map(\.uid)), consent.count == lines.count else {
            throw SoundError.consent
        }
        let history = Dictionary(previous.map { ($0.id, $0) }, uniquingKeysWith: { _, last in last })
        var results: [SoundSuggestion] = []
        var last: [String: Int] = [:]
        for (position, line) in lines.enumerated() {
            try Task.checkCancellation()
            for hit in SoundRecognizer.recognize(line.text, dialogue: line.dialogue) {
                guard let entry = catalog[hit.event] else { continue }
                var item = SoundSuggestion(uid: line.uid, segmentID: line.segmentID, evidence: line.text,
                    subject: subject(hit, kind: entry.kind), event: hit.event, tense: hit.tense,
                    occurred: hit.occurred, kind: entry.kind, prompt: entry.prompt)
                if let old = history[item.id] {
                    item = item.keeping(old, segmentID: line.segmentID)
                } else if hit.occurred {
                    // 一句至多一条新建议，相同动作至少间隔四句，环境声不密集重铺。
                    let spacing = entry.kind == "sfx" ? 4 : 24
                    if results.last.map({ $0.uid == line.uid && $0.occurred }) == true
                        || position - (last[hit.event] ?? -spacing) < spacing { continue }
                }
                if hit.occurred { last[hit.event] = position }
                results.append(item)
            }
        }
        return results
    }

    private static func subject(_ hit: SoundRecognizer.Hit, kind: String) -> String {
        let text = String(hit.lead.suffix(14)).trimmingCharacters(in: CharacterSet(charactersIn: " ＿“"))
        return text.isEmpty ? (kind == "ambience" ? "环境" : "未指明") : text
    }
}

extension SoundLibrary {
    func review(projectURL: URL, chapterID: Int64) throws -> SoundReview {
        let dir = try SoundFiles.folder(projectURL)
        return try SoundFiles.read(dir.appendingPathComponent("review-\(chapterID).json"), fallback: SoundReview())
    }

    func saveReview(_ review: SoundReview, projectURL: URL, chapterID: Int64) throws {
        let dir = try SoundFiles.folder(projectURL)
        try JSONEncoder().encode(review).write(to: dir.appendingPathComponent("review-\(chapterID).json"), options: .atomic)
    }
}
