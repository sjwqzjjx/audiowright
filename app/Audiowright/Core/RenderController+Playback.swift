// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

/// 没加载的句子在后台读出的快照。
struct PlaybackLookup {
    enum State {
        case found(SegmentInfo)
        /// 库里确实没有这句（被删除）。
        case missing
        /// 读库失败（例如库忙）：不能当成“找不到”。
        case failed
    }

    var state: State
    var fetchedAt: ContinuousClock.Instant

    /// 读一句：找不到和读库失败分开。
    static func read(_ fetch: () throws -> SegmentInfo) -> State {
        do {
            return .found(try fetch())
        } catch ProjectError.NotFound {
            return .missing
        } catch {
            return .failed
        }
    }
}

/// 播放器问“这句现在能不能播”：ChapterPlayer 每个重试间隔都会走到，所以在主线程上只用已加载的数据，
/// 没加载的章从后台读库的快照里判断（过期就在后台再读一次）。
extension RenderController {
    static let playbackLookupPendingText = "正在读取这句的合成状态，请稍候"
    static let playbackLookupFailedText = "读取这句的合成状态失败，稍后重试"
    /// 快照超过这个时长就在后台重读。过期的“已就绪”不再采信（可能刚被改成过时），
    /// 过期的其他状态先用旧值（只会多挡一会儿，渲染完成事件会直接改成就绪）。
    static let playbackLookupMaxAge: Duration = .seconds(1)
    /// 这么久没再读的快照在下一次读库时清掉。
    static let playbackLookupTTL: Duration = .seconds(60)

    /// 渲染暂停只影响还需要合成的句子。已排音频播完时，原来的缺口可能已经补齐。
    func playbackBlockedReason(_ segmentID: Int64) -> String? {
        if !isHeldForCasting, !isHeldForReadback, !limitedToLocal, cloudPausedMessage == nil,
           state == .running || state == .idle {
            return nil
        }
        let found: SegmentInfo
        if let loaded = store.segment(segmentID) {
            found = loaded
        } else {
            guard let lookup = cachedPlaybackLookup(segmentID) else { return Self.playbackLookupPendingText }
            switch lookup.state {
            case .missing: return "找不到这句，请重新选择"
            case .failed: return Self.playbackLookupFailedText
            case .found(let segment):
                if segment.status == .ready, ContinuousClock.now - lookup.fetchedAt > Self.playbackLookupMaxAge {
                    return Self.playbackLookupPendingText
                }
                found = segment
            }
        }
        // 已就绪的句子有成品缓存，不依赖合成通道
        if found.status == .ready { return nil }
        if isHeldForCasting { return "选角进行中，本机合成已暂停；选角结束后再播放这句" }
        if isHeldForReadback { return "逐句回听中，合成已暂停；回听结束后再播放这句" }
        if castingBlocksRendering { return "正在等待选角，暂时不合成；选角开始或结束后再播放" }
        switch state {
        case .running, .idle: break
        case .paused: return resumeBlockedReason ?? "合成已暂停，请先继续渲染"
        case .stopped: return "渲染器没有在运行"
        case .engineUnavailable: return "合成引擎不可用，请先重试连接"
        case .storageUnavailable: return "存放位置不可用，请处理后重试"
        }
        if cloudPaused(for: found) { return "云端已暂停，恢复云端合成后再播放这句" }
        if allowsLocalWarmup(found) { return nil }
        return found.kind == .dialogue ? "这句台词要等选角确认后再合成" : "这句的声音要等选角确认后再合成"
    }

    /// 预先在后台读好这些句子（没加载的章），之后的判定不再等待。
    func preparePlaybackChecks(_ ids: [Int64]) async {
        let missing = ids.filter { store.segment($0) == nil }
        guard !missing.isEmpty else { return }
        await fetchPlaybackLookups(missing)
    }

    /// 取快照；没有或过期时在后台重读（同一句只排一次）。
    private func cachedPlaybackLookup(_ id: Int64) -> PlaybackLookup? {
        let cached = playbackLookup[id]
        let stale = cached.map { ContinuousClock.now - $0.fetchedAt > Self.playbackLookupMaxAge } ?? true
        if stale, !playbackLookupPending.contains(id) {
            playbackLookupPending.insert(id)
            Task { await fetchPlaybackLookups([id]) }
        }
        return cached
    }

    private func fetchPlaybackLookups(_ ids: [Int64]) async {
        let project = store.project
        let fetched = await Task.detached {
            ids.map { id in (id, PlaybackLookup.read { try project.segment(id: id) }) }
        }.value
        let now = ContinuousClock.now
        playbackLookup = playbackLookup.filter { now - $0.value.fetchedAt <= Self.playbackLookupTTL }
        for (id, state) in fetched {
            playbackLookup[id] = PlaybackLookup(state: state, fetchedAt: now)
            playbackLookupPending.remove(id)
        }
    }

    /// 渲染事件：合成好的句子直接改成就绪；开始合成、合成失败的句子下次判定时重读。
    func notePlaybackEvents(_ events: [CoreEvent]) {
        guard !playbackLookup.isEmpty else { return }
        for event in events {
            switch event {
            case let .segmentReady(id, _, _, _):
                guard case .found(var segment) = playbackLookup[id]?.state else { continue }
                segment.status = .ready
                playbackLookup[id] = PlaybackLookup(state: .found(segment), fetchedAt: .now)
            case let .segmentStarted(id, _), let .segmentRenderFailed(id, _, _, _):
                playbackLookup[id]?.fetchedAt = Self.expiredInstant
            default:
                break
            }
        }
    }

    /// 改字、切章、进度变化后：快照都标成过期（下次判定时重读），不清空，免得界面闪“正在读取”。
    func expirePlaybackLookups() {
        let expired = Self.expiredInstant
        for id in playbackLookup.keys { playbackLookup[id]?.fetchedAt = expired }
    }

    private static var expiredInstant: ContinuousClock.Instant {
        .now - playbackLookupMaxAge - .milliseconds(1)
    }

    /// 关闭项目时清空。
    func clearPlaybackLookups() {
        playbackLookup = [:]
        playbackLookupPending = []
    }
}
