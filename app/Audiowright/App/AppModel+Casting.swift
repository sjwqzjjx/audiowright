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
        casting = c
        await c.load()
        // App 崩溃遗留的“进行中”已读成暂停；真在跑的只有本进程启动的任务
    }

    private func castingActiveChanged(_ active: Bool) {
        guard let renderer else { return }
        if active {
            guard renderer.state != .paused else { return }
            renderer.pause()
            renderer.pausedForCasting = true
        } else if renderer.pausedForCasting {
            renderer.resume()
        }
    }

    /// 点“开始选角”：OpenAI 兼容接口首次发往某主机（或地址换了）时先弹确认。
    func beginCasting() async {
        guard let store = project, let casting, !casting.isRunning else { return }
        let resolution = settings.castingResolution
        if let host = resolution.host, store.castingConsentHost != host {
            castingConsentHost = host
            return
        }
        await runCasting(resolution)
    }

    /// 确认发送：记下主机名再开始。
    func confirmCastingConsent() async {
        guard let host = castingConsentHost, let store = project else { return }
        castingConsentHost = nil
        await store.writeConsentHost(host)
        await beginCasting()
    }

    func resumeCasting() async {
        guard let store = project, let casting else { return }
        let resolution = settings.castingResolution
        if let host = resolution.host, store.castingConsentHost != host {
            castingConsentHost = host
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
    }

    /// 单人 / 多人切换：已合成的台词过时，重启渲染器。
    func setNarrationMode(_ mode: NarrationMode) async {
        guard let store = project, store.narrationMode != mode else { return }
        guard await store.writeNarrationMode(mode) else { return }
        await renderer?.restart()
        await store.refreshAfterStaleChange()
    }

    // MARK: - 生成有声书与费用确认

    /// “生成有声书”：会用到云端声音且云端可用时先确认费用。
    func generateBook() async {
        guard let store = project, let renderer else { return }
        if settings.cloudUsable(secrets: credentials) {
            let project = store.project
            let voice = store.voiceID
            let price = settings.volcPriceMicro
            do {
                let estimate = try await Task.detached {
                    try project.estimateCloudCost(voiceIdDefault: voice, priceMicroYuanPer10kChars: price)
                }.value
                if estimate.segments > 0 {
                    costConfirm = estimate
                    return
                }
            } catch {
                store.banner = "估算云端费用失败：\(CoreErrorText.message(error))"
                return
            }
        }
        await renderer.enqueueBook()
    }

    func confirmCost() async {
        costConfirm = nil
        await renderer?.enqueueBook()
    }

    // MARK: - 云端设置

    /// 云端设置改了：上限写进当前书，渲染器按新选项重启。
    func applyCloudSettings() async {
        if let store = project { await applySpendLimit(to: store) }
        await renderer?.apply(cloud: settings.cloudRenderOptions(secrets: credentials))
        if renderer?.spendLimitMessage != nil { renderer?.resumeAfterSpendLimit() }
    }

    func applySpendLimit(to store: ProjectStore) async {
        let limit = settings.cloudSpendLimitMicro
        await store.write { try $0.setCloudSpendLimit(limitMicroYuan: limit) }
    }

    /// 横幅“换成本机声音”。
    func replaceCloudVoices() async {
        await renderer?.replaceCloudVoicesWithLocal()
    }
}
