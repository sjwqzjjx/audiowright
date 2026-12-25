// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

/// 选角、朗读模式、云端费用确认与云端设置的串联。
extension AppModel {
    /// 本机选角才需要等待合成清空。远程请求与本机合成并行。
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
            // 多人导入后的选角被放弃（或没启动起来）：不再等审核，回到暂停，不擅自合成
            if awaitingCastingApply, casting?.phase == .idle { abandonAwaitingCasting(Self.castingDiscardedHint) }
        }
    }

    /// 不再等选角：回到刚导入时的暂停状态，由用户决定重新选角还是继续渲染。
    func stopAwaitingCasting() {
        guard awaitingCastingApply else { return }
        awaitingCastingApply = false
        renderer?.pauseAfterImport()
    }

    static let castingDiscardedHint = "已放弃选角，合成已暂停：可以在“选角”页重新选角，或点“继续渲染”先用书的声音合成"
    /// 没配 OpenAI 兼容接口时开始选角（选角只走云端接口）。
    static let castingNeedsEndpointHint = "多人演播的自动选角需要先在设置里配置 OpenAI 兼容接口"

    /// 多人导入后不等选角了（放弃、或没启动起来）：停下来并说一声。
    func abandonAwaitingCasting(_ hint: String) {
        guard awaitingCastingApply else { return }
        stopAwaitingCasting()
        banner = hint
    }

    /// 点击时固定接口和范围，配好就直接开始，不再另外确认；没有选中有效章节时绝不回退到全书。
    func beginCasting() async {
        guard let store = project, let casting, casting.store === store, !casting.isRunning else { return }
        if case .paused = casting.phase {
            await resumeCasting()
            return
        }
        let scope: CastingScope
        if casting.chapterOnly {
            guard let chapter = store.selectedChapter else {
                casting.error = "请先选择要选角的章节"
                return
            }
            scope = .chapters(chapterIds: [chapter.id])
        } else {
            scope = .book
        }
        await runCasting(settings.castingEndpoint, scope: scope)
    }

    func rerunCastingChapter() async {
        guard let casting, let chapter = project?.selectedChapter, casting.canRerun(chapter.id) else { return }
        await runCasting(settings.castingEndpoint, rerun: chapter.id)
    }

    /// 恢复任务的范围由项目里保存的任务决定，不能用当前复选框重建。
    func resumeCasting() async {
        guard let casting, casting.canResume else { return }
        await runCasting(settings.castingEndpoint)
    }

    private func runCasting(_ endpoint: CastingEndpoint, scope: CastingScope? = nil, rerun: Int64? = nil) async {
        guard let store = project, let casting, casting.store === store, !casting.isRunning else { return }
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
            if scope == .book, renderer?.beginImportCasting() == true {
                awaitingCastingApply = true
                banner = nil
            }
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
        guard project === store, self.casting === casting else { return }
        if generateAfterApply, casting.phase == .idle {
            await withCostConfirm(.generateAfterCasting)
        } else {
            afterEdit()
        }
    }

    /// 单人 / 多人切换：已合成的台词过时，重启渲染器。
    func setNarrationMode(_ mode: NarrationMode) async {
        guard let store = project, store.narrationMode != mode else { return }
        guard await store.writeNarrationMode(mode) else { return }
        await renderer?.restart()
        await store.refreshAfterStaleChange()
        guard project === store else { return }
        afterEdit()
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
