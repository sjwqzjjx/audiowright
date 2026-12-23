// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import AWInference
import Foundation

/// 外部对齐工具产出的同名 WAV + JSON，所有时间戳已经换算成工程帧。
struct DialogueAlignment: Decodable {
    let sha256: String
    let texts: [String]
    let marks: [[DialogueMark]]
    let joins: [Int: Int]

    static func load(_ url: URL, lines: [DialogueLine]) throws -> DialogueMaster {
        let sidecar = url.deletingPathExtension().appendingPathExtension("json")
        let table = try JSONDecoder().decode(Self.self, from: DialogueAudio.read(sidecar, limit: 8<<20))
        let bytes = try DialogueAudio.read(url, limit: 80<<20)
        guard table.sha256 == DialogueAudio.hash(bytes), table.texts == lines.map(\.text),
              table.marks.count == lines.count else {
            throw DialogueError("音频摘要、对齐表或朗读稿与所选范围不一致。")
        }
        return try DialogueMaster(lines: lines, pcm: DialogueAudio.decode(bytes), marks: table.marks, joins: table.joins)
    }
}

struct DialogueScene: Identifiable, Sendable {
    let id: Int64
    let title: String
    let rows: [SegmentInfo]

    func selection(focus: Int64?) -> ClosedRange<Int> {
        if let marked = DialogueProject.marked(rows.map(\.textRaw)) { return marked }
        let i = rows.firstIndex { $0.id == focus } ?? rows.firstIndex { $0.kind == .dialogue } ?? 0
        return i...min(i+9, rows.count-1)
    }
}

/// 查询和音频处理由后台任务调用。只读取就绪的逐句成品，不绕开渲染器发起新的付费或克隆请求。
struct DialogueProject: Sendable {
    let project: Project
    let url: URL
    let chapter: Int64
    /// 渲染器配置的兜底声音。
    var fallback = ""

    /// 标记写在正文里会被念出来，界面据此提醒。
    static func hasMarkers(_ rows: [SegmentInfo]) -> Bool {
        rows.contains { marker.matches($0.textSpoken) }
    }

    /// 去掉标记后的朗读稿。原文不动，所以选区仍能按原文里的标记预选。
    static func markerEdits(_ rows: [SegmentInfo]) -> [SpokenEdit] {
        rows.filter { marker.matches($0.textSpoken) }.map { row in
            SpokenEdit(id: row.id, text: marker.replacing(row.textSpoken, with: "").trimmingCharacters(in: .whitespacesAndNewlines))
        }
    }

    private static let marker = SoundPattern(#"(?i)\[/?(?:对话|dialogue)\]"#)

    static func marked(_ texts: [String]) -> ClosedRange<Int>? {
        let lower = texts.map { $0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() }
        for (i, text) in lower.enumerated() {
            for (begin, end) in [("[对话]", "[/对话]"), ("[dialogue]", "[/dialogue]")] where text.hasPrefix(begin) {
                guard let last = lower.indices.first(where: { $0 >= i && lower[$0].hasSuffix(end) }) else { continue }
                let a = text == begin ? i+1 : i, b = lower[last] == end ? last-1 : last
                if a <= b { return a...b }
            }
        }
        return nil
    }

    func scenes() throws -> [DialogueScene] {
        let segments = try project.segments(chapterId: chapter, offset: 0, limit: .max)
        let anchors = try project.scenes(chapterId: chapter)
        var boundaries: [Int64: SceneInfo] = [:]
        for anchor in anchors {
            if let start = anchor.start { boundaries[start] = anchor }
        }
        var result: [DialogueScene] = [], rows: [SegmentInfo] = []
        var scene: SceneInfo?
        func flush() {
            guard !rows.isEmpty else { return }
            let place = [scene?.place, scene?.moment].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
            result.append(.init(id: scene?.id ?? 0, title: place.isEmpty ? "片段 \(result.count+1)" : place, rows: rows))
            rows.removeAll()
        }
        for s in segments {
            if let boundary = boundaries[s.id] {
                flush()
                scene = boundary
            }
            if s.kind == .dialogue || s.kind == .narration, !s.textSpoken.isEmpty {
                rows.append(s)
            } else { flush() }
        }
        flush()
        return result
    }

    static func authorize(_ lines: [DialogueLine], vault: VoiceVault = .shared) throws {
        var verified = Set<String>()
        for line in lines where line.voice.hasPrefix("clone:") {
            if verified.insert(line.voice).inserted { _ = try vault.reference(for: line.voice) }
            let parts = line.voice.split(separator: ":")
            guard parts.count == 4, UInt32(parts[2]) == line.revision,
                  line.parameters["fingerprint"] == String(parts[3]) else { throw VoiceVaultError.conflict }
        }
    }

    struct Batch: Sendable {
        let lines: [DialogueLine]
        let clips: [[Float]]
        let leads: [Int]
        let store: DialogueStore
    }

    /// 当前逐句缓存被清理、过期时也能打开旧母带。跨场景或重排后不能沿用原区间。
    func archive(scene: Int64, ids: [Int64]) throws -> DialogueStore {
        guard (1...120).contains(ids.count),
              try scenes().contains(where: { item in
                  guard item.id == scene, let start = item.rows.firstIndex(where: { $0.id == ids.first }) else { return false }
                  return item.rows.dropFirst(start).prefix(ids.count).map(\.id) == ids
              }) else { throw DialogueError("请选择同一场景的连续台词，最多 120 句。") }
        let first = try project.textIdentity(id: ids[0]).uid
        let last = try project.textIdentity(id: ids[ids.count-1]).uid
        return DialogueStore(project: url, scene: scene, first: first, last: last)
    }

    /// 声音直接取章节拼接的结果：首尾静音已裁，句级与章级增益、句间停顿都和正文播放一致。
    func batch(scene: Int64, ids: [Int64], audio: Bool = true) throws -> Batch {
        let store = try archive(scene: scene, ids: ids)
        let cast = Dictionary(uniqueKeysWithValues: try project.characters().map { ($0.id, $0) })
        let lines = try ids.map { id in try Task.checkCancellation(); return try line(id, cast: cast) }
        let present = zip(ids, lines).compactMap { id, line in line.map { (id, $0) } }
        guard !present.isEmpty else { throw DialogueError("所选范围没有可以朗读的句子。") }
        try Self.authorize(present.map(\.1))
        guard audio else { return Batch(lines: present.map(\.1), clips: [], leads: [], store: store) }
        let parts = try project.dialogueClips(chapterId: chapter, segmentIds: present.map(\.0))
        guard parts.map(\.segmentId) == present.map(\.0) else { throw DialogueError("工程已变化，请刷新后重试。") }
        let clips = parts.map { part -> [Float] in
            var samples = [Float](repeating: 0, count: part.pcmF32le.count / 4)
            _ = samples.withUnsafeMutableBytes { part.pcmF32le.copyBytes(to: $0) }
            return samples
        }
        let leads = parts.map { Int($0.leadFrames) }
        try DialogueMaster.validate(clips, count: present.count, leads: leads)
        return Batch(lines: present.map(\.1), clips: clips, leads: leads, store: store)
    }

    /// 只有标点的空白句没有声音，返回 nil。旧工程的成品没有清单：照常使用，拿不到的记“未知”，
    /// 绝不要求重新合成（云端声音会再次计费）。
    private func line(_ id: Int64, cast: [Int64: CharacterInfo]) throws -> DialogueLine? {
        let row = try project.segment(id: id)
        let identity = try project.textIdentity(id: id)
        guard row.chapterId == chapter, row.status == .ready else {
            throw DialogueError("第 \(row.idx+1) 句还没有生成好的声音，请先在正文中生成。")
        }
        guard let path = try project.segmentAudioPath(segmentId: id) else {
            if row.textSpoken.contains(where: { $0.isLetter || $0.isNumber }) {
                throw DialogueError("第 \(row.idx+1) 句的声音文件缺失，请在正文中重新合成这一句。")
            }
            return nil
        }
        let key = URL(fileURLWithPath: path).deletingPathExtension().lastPathComponent
        let expected = url.resolvingSymlinksInPath().appending(path: "cache/audio/\(key.prefix(2))/\(key).wav")
        guard !key.isEmpty, key.allSatisfy(\.isHexDigit),
              URL(fileURLWithPath: path).resolvingSymlinksInPath().path == expected.path else {
            throw DialogueError("逐句缓存路径或版本不匹配。")
        }
        let speaker = row.characterId.flatMap { cast[$0] }
        var params = ["performance": identity.performance, "character": row.characterId.map(String.init) ?? ""]
        let voice: String, revision: UInt32
        if let m = try project.renderManifest(segmentId: id) {
            voice = m.voiceId
            revision = m.voiceRevision
            params.merge(["model": m.modelId, "version": m.modelVersion, "engine": m.engine, "profile": m.modelProfile,
                          "seed": String(m.seed), "style": m.style ?? "", "language": m.language,
                          "keyVersion": String(m.keyVersion), "fingerprint": m.referenceFingerprint ?? "",
                          "degraded": String(m.degraded)]) { $1 }
        } else {
            let current = try project.segmentVoice(segmentId: id, voiceIdDefault: fallback, priceMicroYuanPer10kChars: 0).voiceId
            voice = current.isEmpty ? Self.unknown : current
            let parts = voice.split(separator: ":")
            let clone = voice.hasPrefix("clone:") && parts.count == 4
            revision = clone ? UInt32(parts[2]) ?? 0 : 0
            for key in ["model", "version", "engine", "profile", "seed"] { params[key] = Self.unknown }
            params["fingerprint"] = clone ? String(parts[3]) : ""
        }
        return DialogueLine(uid: identity.uid, version: identity.version, text: row.textSpoken,
                            role: speaker?.name ?? (row.kind == .narration ? "旁白" : "未分配"), voice: voice,
                            revision: revision, language: row.lang, renderKey: key, parameters: params)
    }

    static let unknown = "未知"

    /// 母带里的一句对应正文哪一句。
    func segment(of line: DialogueLine, in ids: [Int64]) throws -> Int64 {
        guard let id = try ids.first(where: { try project.textIdentity(id: $0).uid == line.uid }) else {
            throw DialogueError("这一句已不在所选范围，请刷新。")
        }
        return id
    }

    /// 识别过程可能较长，提交前再次核对场景、文字版本、声音和就绪的渲染键。
    func commit(_ master: DialogueMaster, scene: Int64, ids: [Int64]) throws {
        let current = try batch(scene: scene, ids: ids, audio: false)
        guard current.lines == master.lines else { throw DialogueError("工程已变化，请刷新并同步。") }
        try Task.checkCancellation()
        try current.store.save(master)
    }

    static func review(_ master: DialogueMaster, clips: [[Float]], leads: [Int] = [], limits: DialogueLimits,
                       executable: URL, models: URL) async throws -> DialogueMaster {
        try authorize(master.source + master.lines)
        let session = try ReadbackSession(executable: executable, modelsRoot: models)
        let result: Result<DialogueMaster, any Error>
        do {
            result = .success(try await review(master, clips: clips, leads: leads, limits: limits) {
                try await session.transcribe(audio: $0, language: $1)
            })
        } catch { result = .failure(error) }
        await session.close()
        return try result.get()
    }

    /// 回听可能要几分钟，其间授权可能被撤销，所以每句之前和全部听完后都再核对。
    static func review(_ master: DialogueMaster, clips: [[Float]], leads: [Int] = [], limits: DialogueLimits,
                       authorize: ([DialogueLine]) throws -> Void = { try DialogueProject.authorize($0) },
                       transcribe: (URL, String) async throws -> String) async throws -> DialogueMaster {
        try authorize(master.source + master.lines)
        let folder = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false,
                                               attributes: [.posixPermissions: 0o700])
        defer { try? FileManager.default.removeItem(at: folder) }
        var heard: [String] = []
        for i in master.source.indices {
            try Task.checkCancellation()
            try authorize([master.source[i], master.lines[i]])
            let url = folder.appending(path: "\(i).wav")
            try DialogueAudio.write(master.reviewSamples(i), to: url)
            heard.append(try await transcribe(url, master.lines[i].language))
        }
        try authorize(master.source + master.lines)
        var result = master
        try result.check(heard, limits: limits, fallback: clips, leads: leads)
        return result
    }
}

extension DialogueProject {
    private static let exported: Set<String> = ["dialogue.wav", "dialogue.srt"]

    /// 只有保存面板确认过替换才传 `replacing`。里面还有别的文件时不动它，免得误删。
    static func export(_ master: DialogueMaster, to folder: URL, replacing: Bool = false,
                       authorize: ([DialogueLine]) throws -> Void = { try DialogueProject.authorize($0) }) throws {
        guard folder.isFileURL else { throw DialogueError("请选择本地目录。") }
        try authorize(master.lines)
        let fm = FileManager.default
        let exists = (try? fm.attributesOfItem(atPath: folder.path)) != nil
        if exists {
            guard replacing else { throw DialogueError("已有同名文件夹，请换一个名称。") }
            let kind = try fm.attributesOfItem(atPath: folder.path)[.type] as? FileAttributeType
            guard kind == .typeDirectory,
                  exported.union([".DS_Store"]).isSuperset(of: try fm.contentsOfDirectory(atPath: folder.path)) else {
                throw DialogueError("这个位置还有其他文件，没有覆盖。请换一个名称。")
            }
        }
        let temporary = folder.deletingLastPathComponent().appending(path: ".dialogue-\(UUID().uuidString)")
        try fm.createDirectory(at: temporary, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        defer { try? fm.removeItem(at: temporary) }
        try DialogueAudio.write(master.samples, to: temporary.appending(path: "dialogue.wav"))
        try Data(master.subtitles.utf8).write(to: temporary.appending(path: "dialogue.srt"), options: .withoutOverwriting)
        try Task.checkCancellation()
        try authorize(master.lines)
        if exists { _ = try fm.replaceItemAt(folder, withItemAt: temporary) }
        else { try fm.moveItem(at: temporary, to: folder) }
    }
}
