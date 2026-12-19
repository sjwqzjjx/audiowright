// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AppKit
import Foundation
import MediaPlayer

/// 系统“正在播放”与媒体键：标题 = 章名，专辑 = 书名；播放 / 暂停 / 切换、下一曲 = 下一句、上一曲 = 上一句。
@MainActor
final class NowPlayingBridge {
    private weak var player: ChapterPlayer?
    private weak var model: AppModel?
    private var registered = false
    private var last: Snapshot?

    private struct Snapshot: Equatable {
        let chapter: Int64?
        let state: ChapterPlayer.State
        let rate: Float
        let duration: UInt64
        let second: UInt64
    }

    func attach(player: ChapterPlayer, model: AppModel) {
        self.player = player
        self.model = model
        player.onTick = { [weak self] in self?.update() }
        registerCommands()
    }

    func detach() {
        player = nil
        last = nil
        MPNowPlayingInfoCenter.default().nowPlayingInfo = nil
        MPNowPlayingInfoCenter.default().playbackState = .stopped
    }

    /// 每次 tick 调：状态、章、倍速、总时长或整秒位置变了才写（避免每秒 30 次写系统）。
    func update() {
        guard let player else { return }
        let snap = Snapshot(chapter: player.chapterID, state: player.state, rate: player.rate,
                            duration: player.durationMs, second: player.positionMs / 1000)
        guard snap != last else { return }
        last = snap
        let center = MPNowPlayingInfoCenter.default()
        guard player.isActive, let chapter = player.chapterID, let store = model?.project else {
            center.nowPlayingInfo = nil
            center.playbackState = .stopped
            return
        }
        let title = store.chapters.first { $0.id == chapter }?.displayTitle ?? ""
        center.nowPlayingInfo = [
            MPMediaItemPropertyTitle: title,
            MPMediaItemPropertyAlbumTitle: store.summary.title,
            MPMediaItemPropertyPlaybackDuration: Double(player.durationMs) / 1000,
            MPNowPlayingInfoPropertyElapsedPlaybackTime: Double(player.positionMs) / 1000,
            MPNowPlayingInfoPropertyPlaybackRate: player.state == .playing ? Double(player.rate) : 0,
            MPNowPlayingInfoPropertyDefaultPlaybackRate: 1.0,
            MPNowPlayingInfoPropertyMediaType: MPNowPlayingInfoMediaType.audio.rawValue,
        ]
        center.playbackState = player.state == .paused ? .paused : .playing
    }

    private func registerCommands() {
        guard !registered else { return }
        registered = true
        let center = MPRemoteCommandCenter.shared()
        add(center.togglePlayPauseCommand) { await $0.togglePlayback() }
        add(center.playCommand) { model in
            if model.player?.state == .paused { model.player?.resume() } else if model.player?.isActive != true {
                await model.togglePlayback()
            }
        }
        add(center.pauseCommand) { $0.player?.pause() }
        add(center.nextTrackCommand) { await $0.stepPlayback(1) }
        add(center.previousTrackCommand) { await $0.stepPlayback(-1) }
    }

    /// 媒体键回调可能不在主线程：回调本身不带主线程隔离，转到主线程再做。
    private func add(_ command: MPRemoteCommand, _ action: @escaping @MainActor (AppModel) async -> Void) {
        command.isEnabled = true
        command.addTarget { @Sendable [weak self] _ in
            Task { @MainActor in
                guard let model = self?.model else { return }
                await action(model)
            }
            return .success
        }
    }
}

/// 空格播放 / 暂停：本地按键监视器。文字输入框（行内编辑、搜索）有焦点时放行，不抢空格。
@MainActor
final class SpaceKeyMonitor {
    private var token: Any?

    func install(_ action: @escaping @MainActor () -> Bool) {
        guard token == nil else { return }
        token = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { event in
            let mods = event.modifierFlags.intersection([.command, .option, .control, .shift])
            guard event.keyCode == 49, mods.isEmpty, !event.isARepeat else { return event }
            if event.window?.firstResponder is NSText { return event }
            return MainActor.assumeIsolated { action() } ? nil : event
        }
    }

    func remove() {
        if let token { NSEvent.removeMonitor(token) }
        token = nil
    }
}
