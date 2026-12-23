// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

/// 播放：建播放器、播放键、从某句播放、上下句。
extension AppModel {
    /// 打开项目后建播放器。音频输出打不开时不建（制作页播放条灰掉），横幅提示。
    func makePlayer(for store: ProjectStore) {
        let output: AudioOutput
        do {
            output = try AudioOutput()
        } catch {
            banner = "无法打开音频输出，播放不可用：\(CoreErrorText.message(error))"
            return
        }
        let hooks = PlayerHooks(
            hint: { [weak self] id in self?.renderer?.hintPlayback(id) },
            nextChapter: { [weak self] id in ChapterPlayer.nextNarrated(after: id, in: self?.project?.chapters ?? []) },
            chapterChanged: { [weak self] id in await self?.selectChapter(id, fromPlayer: true) },
            blockedReason: { [weak self] id in self?.renderer?.playbackBlockedReason(id) })
        let player = ChapterPlayer(project: store.project, output: output, hooks: hooks)
        self.player = player
        nowPlaying.attach(player: player, model: self)
    }

    /// 播放键（空格、媒体键、播放条）：正在播本章就暂停 / 继续；否则从选中的句子（没有就从章首）开始播。
    func togglePlayback() async {
        guard let player, let store = project, let chapter = store.selectedChapterID else { return }
        if player.isActive, player.chapterID == chapter {
            player.toggle()
        } else if let selected = store.selectedSegmentID {
            await player.play(segment: selected, chapter: chapter)
        } else {
            await player.play(chapter: chapter)
        }
    }

    /// 逐句回听的渲染保护：低内存档暂停渲染并卸载空闲的 TTS 工作进程，高内存档为 nil。
    func readbackRenderHold() -> ReadbackRenderHold? {
        let client = client
        return renderer?.readbackHold(unloadIdle: {
            guard let client else { return }
            _ = try? await client.unloadIdleWorkers()
        })
    }

    /// 逐句回听里试听前：暂停章节播放（保留位置）、停掉单句和声音试听，避免两路同时出声。
    func pausePlaybackForAudition() {
        player?.pause()
        preview.stop()
        voicePreview.stop()
    }

    /// 从某句开始播（句子行的“从这里播放”）。
    func play(from segment: Int64) async {
        guard let player, let store = project, let chapter = store.selectedChapterID else { return }
        store.selectedSegmentID = segment
        await player.play(segment: segment, chapter: chapter)
    }

    /// 上一句 / 下一句：在播就跳；没在播就移动选中的句子。
    func stepPlayback(_ offset: Int) async {
        guard let player, let store = project else { return }
        if player.isActive, player.chapterID == store.selectedChapterID {
            await player.step(offset)
            return
        }
        let ids = store.segments.map(\.id)
        guard !ids.isEmpty else { return }
        let i = store.selectedSegmentID.flatMap { ids.firstIndex(of: $0) } ?? (offset > 0 ? -1 : ids.count)
        store.selectedSegmentID = ids[min(max(i + offset, 0), ids.count - 1)]
    }

    /// 空格是否该交给播放：制作页、有项目、没有弹出面板（含声音库和混音窗口）。
    var acceptsSpaceForPlayback: Bool {
        nav == .studio && project != nil && player != nil && !showSettings && sheet == nil
            && !showVoiceStudio && !showMixStudio
    }
}
