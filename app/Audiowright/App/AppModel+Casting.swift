// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

/// 选角、朗读模式、云端费用确认与云端设置的串联。
extension AppModel {
    /// 打开书时：建选角状态，选角运行期间暂停渲染器。
    func attachCasting(to store: ProjectStore) async {
        let c = CastingStore(store: store)
        c.onActiveChanged = { [weak self] active in self?.castingActiveChanged(active) }
        c.beforeRun = { [weak self, weak c] in
            guard let renderer = self?.renderer, renderer.store === store else { return }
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
            renderer.beginCastingHold()
        } else {
            renderer.releaseCastingHold()
            // 多人导入的自动选角被放弃（或没启动起来）：不再等审核，照常合成
            if awaitingCastingApply, casting?.phase == .idle { abandonAwaitingCasting(Self.castingDiscardedHint) }
        }
    }

    /// 不再等选角：放开导入时暂停的渲染器。
    func stopAwaitingCasting() {
        guard awaitingCastingApply else { return }
        awaitingCastingApply = false
        renderer?.resume()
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

    /// 发送确认里点“取消”：不发送，多人导入时不再等选角。
    func declineCastingConsent() {
        castingConsentHost = nil
        stopAwaitingCasting()
    }

    /// 点“开始选角”：OpenAI 兼容接口首次发往某来源（协议、主机、端口任一变了）时先弹确认。
    /// 接口没配好时没有来源，不问确认，直接走造引擎失败的路径给提示。
    func beginCasting() async {
        guard let store = project, let casting, !casting.isRunning else { return }
        let endpoint = settings.castingEndpoint
        if let origin = endpoint.origin, store.castingConsentHost != origin {
            castingConsentHost = endpoint.host ?? origin
            return
        }
        await runCasting(endpoint)
    }

    /// 确认发送：记下完整来源（scheme://host:port）再开始。
    func confirmCastingConsent() async {
        guard castingConsentHost != nil, let store = project,
              let origin = settings.castingEndpoint.origin else { return }
        castingConsentHost = nil
        await store.writeConsentHost(origin)
        await beginCasting()
    }

    func resumeCasting() async {
        guard let store = project, let casting else { return }
        let endpoint = settings.castingEndpoint
        if let origin = endpoint.origin, store.castingConsentHost != origin {
            castingConsentHost = endpoint.host ?? origin
            return
        }
        do {
            let engine = try makeCastingEngine(endpoint)
            await casting.resume(engine: engine, label: endpoint.label, secondsPerBatch: CastingEndpoint.secondsPerBatch)
        } catch {
            casting.error = Self.castingStartMessage(error)
        }
    }

    private func runCasting(_ endpoint: CastingEndpoint) async {
        guard let casting else { return }
        if case .paused = casting.phase {
            await resumeCasting()
            return
        }
        do {
            let engine = try makeCastingEngine(endpoint)
            await casting.start(engine: engine, label: endpoint.label, secondsPerBatch: CastingEndpoint.secondsPerBatch)
        } catch {
            casting.error = Self.castingStartMessage(error)
            let notConfigured = (error as? CastingEngineFactory.Failure) == .notConfigured
            abandonAwaitingCasting(notConfigured ? Self.castingNeedsEndpointBanner : Self.castingFailedHint)
        }
    }

    /// 引擎建不起来时给用户看的话：接口没配好用固定提示，其余照错误原文。
    private static func castingStartMessage(_ error: Error) -> String {
        (error as? CastingEngineFactory.Failure) == .notConfigured ? castingNeedsEndpointHint : CoreErrorText.message(error)
    }

    /// 应用审核结果：书切到多人模式，渲染器重启（只在启动时读模式和角色声音）。
    func applyCasting() async {
        guard let casting, let store = project else { return }
        guard await casting.apply(localOnly: voicesLocalOnly) else { return }
        await renderer?.restart()
        await store.refreshAfterStaleChange()
        if awaitingCastingApply {
            stopAwaitingCasting()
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
