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
    /// 正在等这一句合成（界面显示“等待合成…”）。
    private(set) var isWaiting = false
    var error: String?
    /// 选角期间渲染器不会合成的句子（多是台词）直接跳过，不干等：界面显示跳过了几句。
    private(set) var castingSkipped = 0
    private(set) var cloudSkipped = 0
    /// 试听控件共用这一行提示，分别说明两种跳过原因。
    var castingSkipNotice: String? {
        var notices: [String] = []
        if castingSkipped > 0 { notices.append("有 \(castingSkipped) 句要等选角确认后再合成，试听已跳过") }
        if cloudSkipped > 0 { notices.append("云端已暂停，试听已跳过 \(cloudSkipped) 句没有缓存的云端声音") }
        return notices.isEmpty ? nil : notices.joined(separator: "。")
    }

    @ObservationIgnored private let play: Play
    @ObservationIgnored private var task: Task<Void, Never>?
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private var skipChapterRequested = false
    @ObservationIgnored var waitTimeout: Duration = .seconds(180)
    @ObservationIgnored var pollInterval: Duration = .milliseconds(250)
    @ObservationIgnored private let audio = PreviewAudio()
    @ObservationIgnored private weak var renderer: RenderController?

    @ObservationIgnored private let usesAudio: Bool

    init(play: Play? = nil) {
        self.play = play ?? { _ in }
        usesAudio = play == nil
    }

    var currentChapterID: Int64? { chapterIndex.flatMap { $0 < plan.count ? plan[$0].chapterId : nil } }

    /// 生成试听计划、交给渲染器优先合成，然后开始逐章播放。
    func start(store: ProjectStore, renderer: RenderController) async {
        stop()
        let gen = generation
        error = nil
        castingSkipped = 0
        cloudSkipped = 0
        if let reason = Self.blockedReason(renderer) {
            error = reason
            return
        }
        self.renderer = renderer
        guard let fresh = await store.write({ try $0.previewPlan() }), gen == generation,
              !Task.isCancelled, !haltIfBlocked() else { return }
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
        generation += 1
        task?.cancel()
        task = nil
        audio.stop()
        isActive = false
        isWaiting = false
        chapterIndex = nil
        segmentIndex = 0
    }

    /// 试听要靠渲染器合成：暂停、选角中、引擎不可用时不开始，半路遇到就停下并说明。
    static func blockedReason(_ renderer: RenderController?) -> String? {
        guard let renderer else { return "渲染器没有在运行" }
        if renderer.isHeldForCasting { return "选角进行中，合成已暂停，暂时不能试听" }
        switch renderer.state {
        case .running, .idle: return nil
        case .paused: return "合成已暂停，不能试听：先处理提示或点“继续渲染”"
        case .stopped: return "渲染器没有在运行"
        case .engineUnavailable, .storageUnavailable: return "合成暂时不可用，不能试听"
        }
    }

    /// 渲染器停了：结束试听并给出原因。返回是否停了。
    private func haltIfBlocked() -> Bool {
        guard let reason = Self.blockedReason(renderer) else { return false }
        stop()
        error = reason
        return true
    }

    private func run(store: ProjectStore) async {
        for (ci, chapter) in plan.enumerated() {
            guard !Task.isCancelled else { return }
            chapterIndex = ci
            skipChapterRequested = false
            for (si, id) in chapter.segmentIds.enumerated() {
                guard !Task.isCancelled, !skipChapterRequested else { break }
                segmentIndex = si
                guard let url = await waitForAudio(store: store, id: id) else {
                    if Task.isCancelled { return }
                    continue
                }
                guard !Task.isCancelled, !skipChapterRequested else { break }
                if usesAudio { await audio.play(url) } else { await play(url) }
            }
            if Task.isCancelled { return }
        }
        isActive = false
        chapterIndex = nil
    }

    /// 每轮先查实际缓存，再按最新声音和渲染状态判断。单独暂停云端时仍试听后面的本机句。
    private func waitForAudio(store: ProjectStore, id: Int64) async -> URL? {
        let project = store.project
        let deadline = ContinuousClock.now + waitTimeout
        let gen = generation
        var requested = false
        isWaiting = true
        defer { if gen == generation { isWaiting = false } }
        while !Task.isCancelled, !skipChapterRequested, ContinuousClock.now < deadline {
            if haltIfBlocked() { return nil }
            let found = try? await Task.detached {
                (try project.segmentAudioPath(segmentId: id), try project.segment(id: id))
            }.value
            guard !Task.isCancelled, !skipChapterRequested, !haltIfBlocked(), let renderer,
                  let (path, segment) = found else { return nil }
            if let path { return URL(fileURLWithPath: path) }
            if segment.status == .failed { return nil }
            if renderer.cloudPaused(for: segment) {
                cloudSkipped += 1
                return nil
            }
            if !renderer.allowsLocalWarmup(segment) {
                castingSkipped += 1
                return nil
            }
            // 排整份计划时这句可能还不允许合成，轮到它时再补排一次，核心会去重。
            if !requested {
                renderer.enqueuePreview([id])
                requested = true
            }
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

    /// 只认当前这个播放器：停掉旧的、开始新的之后，旧播放器迟到的回调不能把新的一句提前结束。
    nonisolated func audioPlayerDidFinishPlaying(_ player: AVAudioPlayer, successfully flag: Bool) {
        let id = ObjectIdentifier(player)
        Task { @MainActor in
            guard let current = self.player, ObjectIdentifier(current) == id else { return }
            self.finish()
        }
    }
}
