// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AVFoundation
import AWCore
import Foundation
import Observation

/// 按章试听：正式渲染前每章抽几句（试听计划）优先合成进缓存，再一章一章按顺序播放。
/// 某句等太久或合成失败就跳过。播放方式可以注入（测试里只记录顺序）。
@Observable
@MainActor
final class PreviewPlayer {
    typealias Play = @MainActor (URL) async -> Void

    private(set) var plan: [PreviewChapter] = []
    private(set) var chapterIndex: Int?
    private(set) var segmentIndex = 0
    private(set) var isActive = false
    var error: String?

    @ObservationIgnored private let play: Play
    @ObservationIgnored private var task: Task<Void, Never>?
    @ObservationIgnored private var skipChapterRequested = false
    @ObservationIgnored var waitTimeout: Duration = .seconds(180)
    @ObservationIgnored var pollInterval: Duration = .milliseconds(250)
    @ObservationIgnored private let audio = PreviewAudio()

    @ObservationIgnored private let usesAudio: Bool

    init(play: Play? = nil) {
        self.play = play ?? { _ in }
        usesAudio = play == nil
    }

    var currentChapterID: Int64? { chapterIndex.flatMap { $0 < plan.count ? plan[$0].chapterId : nil } }

    /// 生成试听计划、交给渲染器优先合成，然后开始逐章播放。
    func start(store: ProjectStore, renderer: RenderController) async {
        stop()
        error = nil
        guard let fresh = await store.write({ try $0.previewPlan() }) else { return }
        plan = fresh.filter { !$0.segmentIds.isEmpty }
        guard !plan.isEmpty else {
            error = "没有可以试听的章节"
            return
        }
        renderer.enqueuePreview(plan.flatMap(\.segmentIds))
        isActive = true
        task = Task { await run(store: store) }
    }

    func skipChapter() {
        skipChapterRequested = true
        audio.stop()
    }

    func stop() {
        task?.cancel()
        task = nil
        audio.stop()
        isActive = false
        chapterIndex = nil
        segmentIndex = 0
    }

    private func run(store: ProjectStore) async {
        for (ci, chapter) in plan.enumerated() {
            chapterIndex = ci
            skipChapterRequested = false
            for (si, id) in chapter.segmentIds.enumerated() {
                guard !Task.isCancelled, !skipChapterRequested else { break }
                segmentIndex = si
                guard let url = await waitForAudio(store: store, id: id) else { continue }
                guard !Task.isCancelled, !skipChapterRequested else { break }
                if usesAudio { await audio.play(url) } else { await play(url) }
            }
            if Task.isCancelled { return }
        }
        isActive = false
        chapterIndex = nil
    }

    /// 等这一句的缓存文件；失败或超时返回 nil（跳过）。
    private func waitForAudio(store: ProjectStore, id: Int64) async -> URL? {
        let project = store.project
        let deadline = ContinuousClock.now + waitTimeout
        while !Task.isCancelled, !skipChapterRequested, ContinuousClock.now < deadline {
            let found = try? await Task.detached { () -> (String?, SegmentStatus) in
                (try project.segmentAudioPath(segmentId: id), try project.segment(id: id).status)
            }.value
            if let path = found?.0 { return URL(fileURLWithPath: path) }
            if found?.1 == .failed { return nil }
            try? await Task.sleep(for: pollInterval)
        }
        return nil
    }
}

/// 播一个 WAV 文件直到结束（或被停止）。
@MainActor
private final class PreviewAudio: NSObject, AVAudioPlayerDelegate {
    private var player: AVAudioPlayer?
    private var done: CheckedContinuation<Void, Never>?

    func play(_ url: URL) async {
        stop()
        guard let p = try? AVAudioPlayer(contentsOf: url) else { return }
        p.delegate = self
        player = p
        await withCheckedContinuation { c in
            done = c
            if !p.play() { finish() }
        }
    }

    func stop() {
        player?.stop()
        player = nil
        finish()
    }

    private func finish() {
        let c = done
        done = nil
        c?.resume()
    }

    nonisolated func audioPlayerDidFinishPlaying(_ player: AVAudioPlayer, successfully flag: Bool) {
        Task { @MainActor in self.finish() }
    }
}
