// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

/// 说话人、情绪、单句声音、角色声音、朗读模式。都是同步数据库写，放后台线程。
extension ProjectStore {
    func character(_ id: Int64?) -> CharacterInfo? {
        guard let id, let row = characterRows[id], row < characters.count else { return nil }
        return characters[row]
    }

    /// 角色在色板里的序号：旁白 0，其余按列表顺序。
    func colorIndex(of characterID: Int64?) -> Int {
        guard let id = characterID, let i = characterRows[id], i < characters.count else { return 0 }
        return characters[i].isNarrator ? 0 : (i % 9) + 1
    }

    /// 实际朗读这一句的声音：单句声音 > （多人模式下）角色声音 > 书的默认声音。
    func effectiveVoice(_ segment: SegmentInfo) -> String {
        if let v = segment.voiceOverride, !v.isEmpty { return v }
        if narrationMode == .multi, let v = character(segment.characterId)?.voiceId, !v.isEmpty { return v }
        return voiceID
    }

    /// 情绪控件能不能用；不能时返回原因（界面置灰并显示）。
    func emotionDisabledReason(_ segment: SegmentInfo) -> String? {
        if narrationMode == .single { return "单人模式不带情绪" }
        if !voiceSupportsEmotion(voiceId: effectiveVoice(segment)) { return "此声音不支持情绪" }
        return nil
    }

    /// 数当前章每个角色的台词。切章后迟到的结果不要。
    func countChapterSpeakers() async {
        guard let chapter = selectedChapterID else {
            chapterSpeakers = [:]
            return
        }
        let counts = await write { project in
            let speakers = try project.segments(chapterId: chapter, offset: 0, limit: UInt32.max)
                .compactMap { $0.kind == .dialogue ? $0.characterId : nil }
            return Dictionary(speakers.map { ($0, 1) }, uniquingKeysWith: +)
        }
        guard let counts, !Task.isCancelled, selectedChapterID == chapter else { return }
        chapterSpeakers = counts
    }

    /// 重新读角色、书的默认声音（应用选角、换成本机声音之后）。
    func reloadVoiceAndCharacters() async {
        let project = project
        do {
            let (chars, voice, mode) = try await Task.detached {
                (try project.characters(), try project.defaultVoiceId(), try project.narrationMode())
            }.value
            characters = chars
            voiceID = voice ?? VoiceCatalog.defaultID
            narrationMode = mode
        } catch {
            banner = CoreErrorText.message(error)
        }
    }

    /// 改一句的说话人（手动改过的句子锁定，选角和批量改都跳过它）。
    func setSpeaker(_ segmentID: Int64, to characterID: Int64) async {
        await write { _ = try $0.setSegmentSpeaker(segmentId: segmentID, characterId: characterID) }
        await reloadSegment(segmentID)
        await reloadVoiceAndCharacters()
    }

    /// 本章所有判给 from 的台词改给 to（跳过锁定句）。返回改了几句。
    func reassignInChapter(from: Int64, to: Int64) async -> UInt32 {
        guard let chapter = selectedChapterID else { return 0 }
        let n = await write { try $0.reassignSpeakerInChapter(chapterId: chapter, fromCharacterId: from, toCharacterId: to) }
        await afterBulkSpeakerChange()
        return n ?? 0
    }

    /// 这一句的规则候选说话人（“张三说”里的“张三”）。
    func ruleCandidate(_ segmentID: Int64) async -> String? {
        let project = project
        return try? await Task.detached { try project.segmentRuleCandidate(segmentId: segmentID) }.value
    }

    /// 本章规则候选同为 candidate 的台词都改给 to。返回改了几句。
    func assignRulePattern(_ candidate: String, to: Int64) async -> UInt32 {
        guard let chapter = selectedChapterID else { return 0 }
        let n = await write {
            try $0.assignRulePatternInChapter(chapterId: chapter, candidate: candidate, toCharacterId: to)
        }
        await afterBulkSpeakerChange()
        return n ?? 0
    }

    /// 改情绪与强度（档位变了才置过时）。
    func setEmotion(_ segmentID: Int64, _ emotion: Emotion, intensity: Float) async {
        await write { try $0.setSegmentEmotion(segmentId: segmentID, emotion: emotion, intensity: intensity) }
        await reloadSegment(segmentID)
    }

    /// 单句换声音（nil 清除）。
    func setVoiceOverride(_ segmentID: Int64, _ voiceID: String?) async {
        await write { _ = try $0.setSegmentVoiceOverride(segmentId: segmentID, voiceId: voiceID) }
        await reloadSegment(segmentID)
    }

    /// 给角色换声音：该角色的句子置过时。
    func setCharacterVoice(_ characterID: Int64, _ voiceID: String?) async {
        let changed = await write { try $0.setCharacterVoice(characterId: characterID, voiceId: voiceID) }
        await reloadVoiceAndCharacters()
        if (changed ?? 0) > 0 { await refreshAfterStaleChange() }
    }

    /// 只写库；渲染器只在启动时读朗读模式，调用方之后要重启渲染器。
    func writeNarrationMode(_ mode: NarrationMode) async -> Bool {
        let ok = await write { _ = try $0.setNarrationMode(mode: mode) } != nil
        if ok { narrationMode = mode }
        return ok
    }

    func reloadSegment(_ id: Int64) async {
        if let fresh = await write({ try $0.segment(id: id) }) { replace(fresh) }
    }

    private func afterBulkSpeakerChange() async {
        await reloadLoadedSegments()
        await reloadVoiceAndCharacters()
        if let chapter = selectedChapterID { scheduleChapterRefresh([chapter]) }
    }

    /// 后台执行一次写；出错写横幅并返回 nil。
    @discardableResult
    func write<T: Sendable>(_ op: @escaping @Sendable (Project) throws -> T) async -> T? {
        let project = project
        do {
            return try await Task.detached { try op(project) }.value
        } catch {
            banner = CoreErrorText.message(error)
            return nil
        }
    }
}
