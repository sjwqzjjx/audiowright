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
            if awaitingCastingApply, casting?.phase == .idle { stopAwaitingCasting() }
        }
    }

    /// 不再等选角：放开导入时暂停的渲染器。
    func stopAwaitingCasting() {
        guard awaitingCastingApply else { return }
        awaitingCastingApply = false
        renderer?.resume()
    }

    /// 发送确认里点“取消”：多人导入时不再等选角。“改用本机模型”：换成本机后直接开始。
    func declineCastingConsent(useLocal: Bool) async {
        castingConsentHost = nil
        if useLocal {
            settings.castingEngine = CastingEngineChoice.local.rawValue
            if awaitingCastingApply { await beginCasting() }
        } else {
            stopAwaitingCasting()
        }
    }

    /// 点“开始选角”：OpenAI 兼容接口首次发往某来源（协议、主机、端口任一变了）时先弹确认。
    func beginCasting() async {
        guard let store = project, let casting, !casting.isRunning else { return }
        let resolution = settings.castingResolution
        if let origin = resolution.origin, store.castingConsentHost != origin {
            castingConsentHost = resolution.host ?? origin
            return
        }
        await runCasting(resolution)
    }

    /// 确认发送：记下完整来源（scheme://host:port）再开始。
    func confirmCastingConsent() async {
        guard castingConsentHost != nil, let store = project,
              let origin = settings.castingResolution.origin else { return }
        castingConsentHost = nil
        await store.writeConsentHost(origin)
        await beginCasting()
    }

    func resumeCasting() async {
        guard let store = project, let casting else { return }
        let resolution = settings.castingResolution
        if let origin = resolution.origin, store.castingConsentHost != origin {
            castingConsentHost = resolution.host ?? origin
            return
        }
        do {
            let engine = try makeCastingEngine(resolution)
            await casting.resume(engine: engine, label: resolution.label, secondsPerBatch: resolution.secondsPerBatch)
        } catch {
            casting.error = CoreErrorText.message(error)
        }
    }

    private func runCasting(_ resolution: CastingEngineResolution) async {
        guard let casting else { return }
        if case .paused = casting.phase {
            await resumeCasting()
            return
        }
        do {
            let engine = try makeCastingEngine(resolution)
            await casting.start(engine: engine, label: resolution.label, secondsPerBatch: resolution.secondsPerBatch)
        } catch {
            casting.error = CoreErrorText.message(error)
        }
    }

    /// 应用审核结果：书切到多人模式，渲染器重启（只在启动时读模式和角色声音）。
    func applyCasting() async {
        guard let casting, let store = project else { return }
        guard await casting.apply(localOnly: settings.localOnly) else { return }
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
