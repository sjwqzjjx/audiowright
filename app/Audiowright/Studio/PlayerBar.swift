// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 编辑器卡片底部的播放条：上一句 / 播放暂停 / 下一句、当前时间、波形进度（可拖动）、总时长、倍速。
/// 播到还没合成的地方时显示“等待合成…”并转圈，合成好后自动接着播。
struct PlayerBar: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let store: ProjectStore

    private var player: ChapterPlayer? { model.player }
    /// 播放器正在播（或停在）当前显示的这一章。
    private var onThisChapter: Bool {
        guard let player, player.isActive else { return false }
        return player.chapterID == store.selectedChapterID
    }

    private var position: Double { onThisChapter ? Double(player?.positionMs ?? 0) / 1000 : 0 }
    private var duration: Double {
        if onThisChapter, let ms = player?.durationMs, ms > 0 { return Double(ms) / 1000 }
        return Double(store.selectedChapter?.estDurationMs ?? 0) / 1000
    }
    private var durationKnown: Bool { onThisChapter && (player?.durationKnown ?? false) }
    private var isPlaying: Bool { onThisChapter && player?.state == .playing }
    private var isBuffering: Bool { onThisChapter && player?.state == .buffering }

    var body: some View {
        HStack(spacing: 12) {
            transport
            Text(Format.clock(seconds: position))
                .font(.system(size: 12, weight: .medium).monospacedDigit())
                .foregroundStyle(p.text2).fixedSize()
            WaveformScrubber(progress: duration > 0 ? position / duration : 0, enabled: onThisChapter) { fraction in
                Task { await player?.seek(toMs: UInt64(fraction * duration * 1000)) }
            }
            .frame(height: 26).frame(minWidth: 160)
            .overlay {
                if isBuffering {
                    bufferingNote
                } else if onThisChapter, let reason = player?.blockedNotice {
                    blockedNote(reason)
                } else if onThisChapter, let skipped = player?.skipNotice {
                    skipNote(skipped)
                }
            }
            Text(durationLabel)
                .font(.system(size: 12).monospacedDigit())
                .foregroundStyle(p.text3).fixedSize()
                .help(durationKnown ? "本章时长" : "已合成部分的时长（本章还没合成完，会变长）")
            speedMenu
        }
        .padding(.horizontal, 12).frame(height: 50)
        .disabled(player == nil)
        .opacity(player == nil ? 0.5 : 1)
    }

    private var durationLabel: String {
        guard onThisChapter else { return Format.clock(seconds: duration) }
        return Format.clock(seconds: duration) + (durationKnown ? "" : "+")
    }

    private var bufferingNote: some View {
        HStack(spacing: 6) {
            if waitingFailed {
                AWIcon("status-failed", size: 12)
            } else {
                SpinningIcon(size: 12, tint: p.amber)
            }
            Text(waitingText).font(.system(size: 11.5, weight: .medium))
        }
        .foregroundStyle(waitingFailed ? p.red : p.amber)
        .padding(.horizontal, 10).padding(.vertical, 4)
        .background(Capsule().fill(p.card.opacity(0.92)))
        .allowsHitTesting(false)
    }

    /// 停在一句现在不会合成的句子上（例如选角期间的台词）：说明原因，点播放再试。
    private func blockedNote(_ reason: String) -> some View {
        HStack(spacing: 6) {
            Image(systemName: "hourglass").font(.system(size: 11, weight: .semibold))
            Text(reason).font(.system(size: 11.5, weight: .medium)).lineLimit(1)
        }
        .foregroundStyle(p.amber)
        .padding(.horizontal, 10).padding(.vertical, 4)
        .background(Capsule().fill(p.card.opacity(0.95)))
        .allowsHitTesting(false)
    }

    /// 播放跳过了一句合成失败的句子：“第 N 句合成失败，已跳过 · 重试”，点“重试”重新合成它。
    private func skipNote(_ s: SkippedSegment) -> some View {
        HStack(spacing: 6) {
            AWIcon("status-failed", size: 12)
            Text(ChapterPlayer.skipText(s)).font(.system(size: 11.5, weight: .medium))
            Text("·").foregroundStyle(p.text3)
            Button("重试") {
                player?.dismissSkipNotice()
                Task { await model.renderer?.regenerate(s.segmentId) }
            }
            .buttonStyle(.plain).font(.system(size: 11.5, weight: .semibold)).foregroundStyle(p.accent)
            .help("重新合成这一句")
        }
        .foregroundStyle(p.red)
        .padding(.horizontal, 10).padding(.vertical, 4)
        .background(Capsule().fill(p.card.opacity(0.95)))
    }

    /// 等的那一句合成失败了：渲染器不会自动再试，要用户点句子上的“重试”。
    private var waitingFailed: Bool {
        guard let id = player?.waitingFor else { return false }
        return store.segment(id)?.status == .failed
    }

    private var waitingText: String {
        if player?.pendingTarget != nil { return ChapterPlayer.pendingText }
        guard let id = player?.waitingFor, let s = store.segment(id) else { return "等待合成…" }
        if s.status == .failed { return "第 \(s.idx + 1) 句合成失败，点该句的“重试”后接着播" }
        return "等待合成第 \(s.idx + 1) 句…"
    }

    private var transport: some View {
        HStack(spacing: 6) {
            transportButton("backward.end.fill", help: "上一句（⌥⌘←）") { await model.stepPlayback(-1) }
            Button { Task { await model.togglePlayback() } } label: {
                ZStack {
                    Circle().fill(p.primary)
                    if isBuffering {
                        SpinningIcon(size: 13, tint: p.onPrimary)
                    } else {
                        Image(systemName: isPlaying ? "pause.fill" : "play.fill")
                            .font(.system(size: 12, weight: .bold)).foregroundStyle(p.onPrimary)
                    }
                }
                .frame(width: 30, height: 30)
            }
            .buttonStyle(.plain)
            .help(isPlaying || isBuffering ? "暂停（空格）" : "播放（空格）：从选中的句子开始")
            transportButton("forward.end.fill", help: "下一句（⌥⌘→）") { await model.stepPlayback(1) }
        }
    }

    private func transportButton(_ symbol: String, help: String, action: @escaping @MainActor () async -> Void) -> some View {
        Button { Task { await action() } } label: {
            Image(systemName: symbol).font(.system(size: 10, weight: .semibold))
                .foregroundStyle(p.text2)
                .frame(width: 26, height: 26)
                .background(Circle().fill(p.hover))
        }
        .buttonStyle(.plain).help(help)
    }

    private var speedMenu: some View {
        Menu {
            ForEach(ChapterPlayer.rates, id: \.self) { rate in
                Button(Self.label(rate)) { player?.setRate(rate) }
            }
        } label: {
            Text(Self.label(player?.rate ?? 1)).font(.system(size: 11.5, weight: .medium).monospacedDigit())
                .foregroundStyle(p.text2)
                .padding(.horizontal, 8).frame(height: 24)
                .background(RoundedRectangle(cornerRadius: 6).fill(p.hover))
        }
        .menuStyle(.button).buttonStyle(.plain).menuIndicator(.hidden).fixedSize()
        .help("播放倍速")
    }

    /// 1.0× / 1.25× / 1.5× / 2.0×
    static func label(_ rate: Float) -> String {
        rate == 1.25 ? "1.25×" : String(format: "%.1f×", rate)
    }
}
