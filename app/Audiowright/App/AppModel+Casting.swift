// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

/// 发送前固定本次操作。恢复任务的范围由项目里保存的任务决定，不能用当前复选框重建。
struct CastingConsent {
    let id = UUID()
    let casting: CastingStore
    let endpoint: CastingEndpoint
    let scope: CastingScope?
    let rangeLabel: String
    var rerunChapter: Int64? = nil

    var onceTitle: String {
        if case .chapters(let ids) = scope, ids.count == 1 { return "仅确认本章" }
        return "仅确认本次"
    }
}

/// 选角、朗读模式、云端费用确认与云端设置的串联。
extension AppModel {
    /// 本机选角才需要等待合成清空。远程请求与本机预热并行。
    func attachCasting(to store: ProjectStore) async {
        let c = CastingStore(store: store)
        c.onActiveChanged = { [weak self] active in self?.castingActiveChanged(active) }
        c.beforeRun = { [weak self, weak c] in
            guard let renderer = self?.renderer, renderer.store === store, renderer.isHeldForCasting else { return }
            if await !renderer.holdForCasting() {
                c?.notice = "等合成中的句子超过 2 分钟，选角已照常开始，这段时间内存占用会偏高"
            }
        }
        casting = c
        await c.load()
        // App 崩溃遗留的“进行中”已读成暂停；真在跑的只有本进程启动的任务
    }

    private func castingActiveChanged(_ active: Bool) {
        guard let renderer else { return }
        if active {
            if activeCastingEndpoint?.isLocalService == false {
                renderer.beginRemoteCasting()
            } else {
                voicePreview.stop()
                renderer.beginCastingHold()
            }
        } else {
            activeCastingEndpoint = nil
            renderer.releaseCastingHold(keepLocalUntilReview: casting?.phase == .review)
            // 多人导入的自动选角被放弃（或没启动起来）：不再等审核，照常合成
            if awaitingCastingApply, casting?.phase == .idle { abandonAwaitingCasting(Self.castingDiscardedHint) }
        }
    }

    /// 不再等选角：放开导入时暂停的渲染器。
    func stopAwaitingCasting() {
        guard awaitingCastingApply else { return }
        awaitingCastingApply = false
        renderer?.finishCastingReview()
    }

    static let castingDiscardedHint = "已放弃选角：先用书的声音照常合成，之后可以在“选角”页重新选角"
    static let castingFailedHint = "选角没能开始：先用书的声音照常合成，修好设置后可以在“选角”页重新选角"
    /// 没配 OpenAI 兼容接口时开始选角（选角只走云端接口）。
    static let castingNeedsEndpointHint = "多人演播的自动选角需要先在设置里配置 OpenAI 兼容接口"
    static let castingNeedsEndpointBanner = castingNeedsEndpointHint + "；现在先用书的声音照常合成，配好后可以在“选角”页开始选角"

    /// 多人导入后不等选角了（放弃、或没启动起来）：和单人导入一样照常合成，并说一声。
    func abandonAwaitingCasting(_ hint: String) {
        guard awaitingCastingApply else { return }
        stopAwaitingCasting()
        banner = hint
    }

    /// 取消首次发送会放开导入限制，取消续跑仍保留原任务。
    func declineCastingConsent() {
        castingConsentHost = nil
        // 补选 / 续跑取消发送时仍保留原任务和审核前的渲染限制。
        if casting?.phase == .idle { stopAwaitingCasting() }
    }

    /// 点击时固定范围；没有选中有效章节时绝不回退到全书。
    func beginCasting() async {
        guard let store = project, let casting, casting.store === store, !casting.isRunning else { return }
        if case .paused = casting.phase {
            await resumeCasting()
            return
        }
        let scope: CastingScope
        let rangeLabel: String
        if casting.chapterOnly {
            guard let chapter = store.selectedChapter else {
                casting.error = "请先选择要选角的章节"
                return
            }
            scope = .chapters(chapterIds: [chapter.id])
            rangeLabel = "仅本章「\(chapter.displayTitle)」"
        } else {
            scope = .book
            rangeLabel = "全书所有参与朗读的章节"
        }
        await requestCasting(CastingConsent(casting: casting, endpoint: settings.castingEndpoint,
                                            scope: scope, rangeLabel: rangeLabel))
    }

    func rerunCastingChapter() async {
        guard let casting, let chapter = project?.selectedChapter, casting.canRerun(chapter.id) else { return }
        await requestCasting(CastingConsent(casting: casting, endpoint: settings.castingEndpoint, scope: nil,
            rangeLabel: "重选「\(chapter.displayTitle)」，并在\(casting.originalRange)内重算输入变化的批次",
            rerunChapter: chapter.id))
    }

    func resumeCasting() async {
        guard let casting, casting.canResume else { return }
        await requestCasting(CastingConsent(casting: casting, endpoint: settings.castingEndpoint,
                                            scope: nil, rangeLabel: casting.resumeRangeLabel + "。输入变化时会在\(casting.originalRange)内重新核对并重算受影响批次"))
    }

    private func requestCasting(_ request: CastingConsent) async {
        guard let store = project, casting === request.casting, request.casting.store === store,
              castingConsent == nil else { return }
        let endpoint = request.endpoint
        if let origin = endpoint.origin, !request.isApproved(in: settings.defaults) {
            castingConsent = request
            castingConsentHost = endpoint.host ?? origin
            return
        }
        await runCasting(endpoint, scope: request.scope, rerun: request.rerunChapter)
    }

    /// “整书沿用”只决定后续是否再问。本次始终按弹窗打开时的范围发送。
    func confirmCastingConsent(id: UUID? = nil, rememberForBook: Bool = false) async {
        guard let request = castingConsent, id == nil || id == request.id,
              let origin = request.endpoint.origin else { return }
        castingConsentHost = nil
        guard let store = project, casting === request.casting, request.casting.store === store else { return }
        guard validateCastingSettings(request) else { return }
        if request.scope == .book || rememberForBook {
            await store.writeConsentHost(origin)
            guard project === store, casting === request.casting, castingConsent == nil else { return }
            guard validateCastingSettings(request) else { return }
            if store.castingConsentHost == origin { request.remember(in: settings.defaults) }
        }
        await runCasting(request.endpoint, scope: request.scope, rerun: request.rerunChapter)
    }

    /// 保存授权会让出主线程，写入前后都要核对。多人导入更换地址时继续等确认，避免误合成。
    private func validateCastingSettings(_ request: CastingConsent) -> Bool {
        let current = settings.castingEndpoint
        guard current != request.endpoint else { return true }
        if awaitingCastingApply, let host = current.host, current.configured {
            castingConsent = CastingConsent(casting: request.casting, endpoint: current,
                                            scope: request.scope, rangeLabel: request.rangeLabel, rerunChapter: request.rerunChapter)
            castingConsentHost = host
        } else {
            request.casting.error = "选角接口或模型已更改，请重新发起选角并确认发送范围"
            if request.casting.phase == .idle { stopAwaitingCasting() }
        }
        return false
    }

    private func runCasting(_ endpoint: CastingEndpoint, scope: CastingScope?, rerun: Int64?) async {
        guard let casting, !casting.isRunning else { return }
        do {
            if scope != nil {
                guard casting.phase == .idle else { return }
            } else if let rerun {
                guard casting.canRerun(rerun) else { return }
            } else {
                guard casting.canResume else { return }
            }
            let engine = try makeCastingEngine(endpoint)
            activeCastingEndpoint = endpoint
            if let rerun {
                await casting.rerun(rerun, engine: engine, label: endpoint.planLabel)
            } else if let scope {
                await casting.start(engine: engine, label: endpoint.planLabel,
                                    secondsPerBatch: CastingEndpoint.secondsPerBatch, scope: scope)
            } else {
                await casting.resume(engine: engine, label: endpoint.planLabel, secondsPerBatch: CastingEndpoint.secondsPerBatch)
            }
        } catch {
            casting.error = Self.castingStartMessage(error)
            let notConfigured = (error as? CastingEngineFactory.Failure) == .notConfigured
            if casting.phase == .idle {
                abandonAwaitingCasting(notConfigured ? Self.castingNeedsEndpointBanner : Self.castingFailedHint)
            }
        }
    }

    /// 引擎建不起来时给用户看的话：接口没配好用固定提示，其余照错误原文。
    private static func castingStartMessage(_ error: Error) -> String {
        (error as? CastingEngineFactory.Failure) == .notConfigured ? castingNeedsEndpointHint : CoreErrorText.message(error)
    }

    /// 应用审核结果：书切到多人模式，渲染器重启（只在启动时读模式和角色声音）。
    func applyCasting(vault: VoiceVault = .shared) async {
        guard let casting, let store = project else { return }
        guard await casting.apply(vault: vault), project === store, self.casting === casting else { return }
        let generateAfterApply = awaitingCastingApply
        awaitingCastingApply = false
        renderer?.finishCastingReview(restarting: true)
        await renderer?.restart()
        guard project === store, self.casting === casting else { return }
        await store.refreshAfterStaleChange()
        if generateAfterApply, project === store, self.casting === casting, casting.phase == .idle {
            await generateBook()
        }
    }

    /// 单人 / 多人切换：已合成的台词过时，重启渲染器。
    func setNarrationMode(_ mode: NarrationMode) async {
        guard let store = project, store.narrationMode != mode else { return }
        guard await store.writeNarrationMode(mode) else { return }
        await renderer?.restart()
        await store.refreshAfterStaleChange()
    }

    /// 横幅“换成本机声音”。
    func replaceCloudVoices() async {
        await renderer?.replaceCloudVoicesWithLocal()
    }
}

extension AppModel {
    /// 声音下拉与自动分配是否只给本机声音：开了“只用本机”，或云端没配好（用不了）时都是。
    var voicesLocalOnly: Bool { settings.localOnly || !settings.cloudUsable(secrets: credentials) }

    /// 角色表里改角色的声音。旁白句用的是书的默认声音，所以旁白行改的是书的声音。
    func setCharacterVoice(_ c: CharacterInfo, to id: String) async {
        guard let store = project else { return }
        if c.isNarrator {
            await setVoice(id)
            return
        }
        await store.setCharacterVoice(c.id, id)
        afterEdit()
    }
}

extension CharacterInfo {
    /// 角色表这一行显示（也是实际用到）的声音：旁白句用书的默认声音，和渲染的取法一致。
    func shownVoiceID(book: String) -> String { isNarrator ? book : (voiceId ?? book) }
}
