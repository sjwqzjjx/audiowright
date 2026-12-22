// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation
import Observation
import SwiftUI

/// 精修面板中的一次选择。预览固定版本和操作，应用前核对预览后的跨窗口编辑。
@MainActor @Observable
final class EditingSession {
    let store: ProjectStore
    var current: Int64?
    var first: Int64?
    var history: EditStatus?
    var identity: TextIdentity?
    var rules: [ReadingRule] = []
    var scenes: [SceneInfo] = []
    var suggestions: [Int64] = []
    var anchors: [RangeAnchor] = []
    var busy = false
    var message: String?
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private var loadedChapter: Int64?

    init(_ store: ProjectStore) {
        self.store = store
        current = store.selectedSegmentID ?? store.segments.first { $0.kind != .heading }?.id
    }

    var selected: SegmentInfo? { current.flatMap(store.segment) }

    var range: (Int64, Int64)? {
        guard let end = selected else { return nil }
        guard let start = first.flatMap(store.segment) else { return (end.id, end.id) }
        return start.idx <= end.idx ? (start.id, end.id) : (end.id, start.id)
    }

    var selection: [SegmentInfo] {
        guard let (a, b) = range, let first = store.segment(a), let last = store.segment(b) else { return [] }
        return store.segments.filter { (first.idx...last.idx).contains($0.idx) }
    }

    func load() async {
        generation += 1
        let serial = generation
        let project = store.project
        guard let ch = store.selectedChapterID else { return }
        let id = current
        let cachedRevision = loadedChapter == ch ? history?.revision : nil
        identity = nil
        do {
            let data = try await Task.detached {
                let status = try project.editStatus()
                let identity = try id.map { try project.textIdentity(id: $0) }
                let tools = status.revision == cachedRevision ? nil :
                    (try project.readingRules(), try project.scenes(chapterId: ch),
                     try project.anchors(chapterId: ch), try project.sceneCandidates(chapterId: ch))
                return (status, identity, tools)
            }.value
            guard generation == serial, ch == store.selectedChapterID else { return }
            (history, identity) = (data.0, data.1)
            if let tools = data.2 {
                loadedChapter = ch
                (rules, scenes, anchors, suggestions) = tools
            }
        } catch {
            if serial == generation { message = CoreErrorText.message(error) }
        }
    }

    func jump(_ id: Int64) async {
        if await store.ensureLoaded(id) { current = id }
    }

    func edit(_ model: AppModel, _ operation: @escaping @Sendable (Project) throws -> Void) async {
        guard !busy, model.project === store else { return }
        busy = true
        message = nil
        defer { busy = false }
        let ok = await store.write { project in
            try operation(project)
            return true
        }
        guard ok == true else { message = store.banner; return }
        await refresh(model)
    }

    /// 精修窗口的撤销 / 重做快捷键：⌥⌘Z / ⇧⌥⌘Z（不占用文本框自己的 ⌘Z）。
    static func historyShortcut(redo: Bool) -> KeyboardShortcut {
        KeyboardShortcut("z", modifiers: redo ? [.option, .command, .shift] : [.option, .command])
    }

    /// 撤销 / 重做按钮的提示。历史被清空时（某一步改动太多、朗读规则升级）显示核心给的说明。
    func historyHelp(redo: Bool) -> String {
        let label = redo ? history?.redo : history?.undo
        if let label { return (redo ? "重做" : "撤销") + label }
        if let notice = history?.notice { return notice }
        return redo ? "没有可重做的操作" : "没有可撤销的操作"
    }

    /// 用户看过历史说明（改动太多、朗读规则升级）后点“知道了”：清掉说明，不改历史。
    func dismissHistoryNotice() async {
        guard history?.notice != nil else { return }
        guard await store.write({ try $0.dismissEditNotice() }) != nil else { return }
        history?.notice = nil
    }

    /// 菜单 / 快捷键命令：按键组合走到撤销或重做；不是历史快捷键时返回 false。
    @discardableResult
    func perform(_ shortcut: KeyboardShortcut, model: AppModel) async -> Bool {
        for redo in [false, true] where shortcut == Self.historyShortcut(redo: redo) {
            await replay(model, redo: redo)
            return true
        }
        return false
    }

    func replay(_ model: AppModel, redo: Bool) async {
        guard !busy, let history, model.project === store else { return }
        busy = true
        message = nil
        defer { busy = false }
        let ok: Bool
        if let renderer = model.renderer {
            ok = await renderer.replayEdit(revision: history.revision, redo: redo)
        } else {
            ok = await store.write {
                try $0.replayEdit(revision: history.revision, redo: redo)
                return true
            } == true
        }
        if !ok { message = store.banner }
        await refresh(model)
    }

    func refresh(_ model: AppModel) async {
        guard model.project === store else { return }
        model.player?.stop()
        model.preview.stop()
        store.expandedSegmentID = nil
        store.editingSegmentID = nil
        await store.reloadVoiceAndCharacters()
        await store.refreshAfterStaleChange()
        if let data = await store.write({ (try $0.chapters(), try $0.summary()) }) {
            (store.chapters, store.summary) = data
        }
        guard model.project === store else { return }
        if selected == nil { current = store.segments.first { $0.kind != .heading }?.id }
        store.selectedSegmentID = current
        first = nil
        model.afterEdit()
        await load()
    }
}
