// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import AWInferenceProtocol
import SwiftUI

/// 未确认前不写偏好，也不改变已经运行的推理服务。
struct VoiceSettings: Equatable, Codable {
    var preferSmall: Bool
    var memoryLimitMB: Int?
    var modelsDirectory: String?
    var keep: Bool

    @MainActor init(_ settings: AppSettings) {
        preferSmall = settings.preferSmall
        memoryLimitMB = settings.memoryLimitMB
        modelsDirectory = settings.modelsDirectory
        keep = settings.keepReadyAudio
    }

    /// 随“切换模型档位”进编辑历史，撤销时还原。
    var encoded: String? {
        (try? JSONEncoder().encode(self)).map { String(decoding: $0, as: UTF8.self) }
    }

    init?(encoded: String) {
        guard let value = try? JSONDecoder().decode(Self.self, from: Data(encoded.utf8)) else { return nil }
        self = value
    }

    /// 与历史里其他列一致：某项现在仍是那一步写入的值才还原，之后另改过的保留。
    func replaying(from: VoiceSettings, to: VoiceSettings) -> VoiceSettings {
        var result = self
        if preferSmall == from.preferSmall { result.preferSmall = to.preferSmall }
        if memoryLimitMB == from.memoryLimitMB { result.memoryLimitMB = to.memoryLimitMB }
        if modelsDirectory == from.modelsDirectory { result.modelsDirectory = to.modelsDirectory }
        if keep == from.keep { result.keep = to.keep }
        return result
    }

    func config(_ current: ServiceConfig) -> ServiceConfig {
        var result = current
        result.preferSmall = preferSmall ? true : nil
        result.memoryLimitMB = InferenceSettings.effectiveMemoryLimitMB(
            userValue: memoryLimitMB, physicalMemoryBytes: ProcessInfo.processInfo.physicalMemory)
        result.modelsRoot = InferenceSettings.modelsRoot(environment: ProcessInfo.processInfo.environment,
            userValue: modelsDirectory, applicationSupport: URL.applicationSupportDirectory)
        return result
    }

    @MainActor func apply(_ model: AppModel) async {
        let settings = model.settings
        settings.preferSmall = preferSmall
        settings.modelsDirectory = modelsDirectory
        settings.memoryLimitMB = memoryLimitMB
        settings.keepReadyAudio = keep
        model.renderer?.keepReadyAudio = keep
        model.configBox.value = settings.serviceConfig
        if let client = model.client {
            do { _ = try await client.reconfigure() }
            catch { model.voiceFailure = error.message }
            await model.refreshEngine()
        }
    }
}

struct PendingVoiceSwitch {
    let store: ProjectStore
    let change: VoiceSwitch
    let plan: VoiceSwitchPlan
    let price: UInt64
    let fallback: String
    let previous: VoiceSettings
    let proposed: VoiceSettings?
    let libraryVersion: Int
    let onlyLocal: Bool
    /// 改动太大、进不了历史：再确认一次，应用后不能撤销。
    var permanent = false

    var cloneIDs: [String] {
        let ids: [String?] = switch change {
        case .narrator(let id), .segment(_, let id), .character(_, let id): [id]
        case .replace(_, let id): [id]
        case .batch(let assignments): assignments.map(\.voiceId)
        default: []
        }
        return ids.compactMap { $0 }.filter { $0.hasPrefix("clone:") }
    }

    @MainActor var summary: String {
        let affected = Set(plan.chapterIds)
        let titles = store.chapters.lazy.filter { affected.contains($0.id) }.prefix(4).map(\.title)
        let cost = plan.cloud
        let money = price == 0 && cost.segments > 0 ? "单价未设置" : "费用上限估计 ¥\(Format.yuanExact(micro: cost.costMicroYuan))"
        let list = titles.joined(separator: "、") + (plan.chapterIds.count > titles.count ? "等" : "")
        let warning = permanent
            ? "这次改动太大，应用后不能撤销，之前的撤销记录也会清空。建议先复制一份项目。\n" : ""
        let muted = plan.mutedReady == 0 ? "" : "\n另有 \(plan.mutedReady) 句在暂不朗读的章里，已有成品会作废，重新打开朗读后要重做。"
        var merging = ""
        if case let .merge(from, into) = change, let a = store.character(from), let b = store.character(into) {
            merging = "“\(a.name)”的全部台词归到“\(b.name)”，并改用它的声音。\n"
        }
        return warning + merging + "影响 \(plan.chapterIds.count) 章、\(plan.segmentIds.count) 句。\(list)\n其中云端 \(cost.segments) 句、\(cost.chars) 字，\(money)。缓存命中可能减少费用。" + muted
    }
}

struct VoiceUndo {
    let revision: Int64?
    let settings: VoiceSettings?
}

extension AppModel {
    func previewSettings(_ edit: (inout VoiceSettings) -> Void) async {
        guard !switchingVoice else { return }
        var next = VoiceSettings(settings)
        edit(&next)
        if project == nil {
            await next.apply(self)
            return
        }
        let target = await RenderProfile.make(config: next.config(settings.serviceConfig)).resolved().profile
        await previewSwitch(.profiles(modelProfile: target.presetKey, cloneModelProfile: target.cloneKey), settings: next)
    }

    /// 算出影响范围并请用户确认。没有句子受影响、也没有成品会作废时没什么可确认的，直接应用。
    func previewSwitch(_ change: VoiceSwitch, settings proposed: VoiceSettings? = nil, expected: Int64? = nil) async {
        guard let item = await planSwitch(change, settings: proposed, expected: expected) else { return }
        guard item.plan.segmentIds.isEmpty, item.plan.mutedReady == 0 else {
            pendingVoiceSwitch = item
            return
        }
        // 设置没变、也没有要重做的：无事可做
        guard item.plan.changed || item.proposed != item.previous else { return }
        do { try await commitSwitch(item, keep: item.proposed != nil && item.previous.keep) }
        catch { voiceFailure = error.localizedDescription }
    }

    private func planSwitch(_ change: VoiceSwitch, settings proposed: VoiceSettings?,
                            expected: Int64?) async -> PendingVoiceSwitch? {
        guard !switchingVoice, let store = project else { return nil }
        switchingVoice = true
        defer { switchingVoice = false }
        let price = settings.volcPriceMicro, fallback = store.voiceID, project = store.project
        pendingVoiceSwitch = nil
        do {
            let plan = try await Task.detached {
                try project.previewVoiceSwitch(change: change, voiceIdDefault: fallback, priceMicroYuanPer10kChars: price)
            }.value
            guard self.project === store else { return nil }
            guard expected == nil || expected == plan.revision else { throw StudioFailure("项目已修改，请重新试配。") }
            guard plan.changed || proposed != nil else { throw StudioFailure("当前已经是这个方案。") }
            return PendingVoiceSwitch(store: store, change: change, plan: plan, price: price,
                fallback: fallback, previous: VoiceSettings(settings), proposed: proposed,
                libraryVersion: voiceLibraryVersion, onlyLocal: voicesLocalOnly)
        } catch {
            voiceFailure = error is StudioFailure ? error.localizedDescription : CoreErrorText.message(error)
            return nil
        }
    }

    private static let keptModelsKey = "aw.voice.keptModels"

    /// 有旧版本模型合成的成品，且用户还没对这个版本选过“保留成品”。
    var showsModelUpdate: Bool {
        guard let renderer, let store = project, renderer.outdatedLines > 0 else { return false }
        let kept = settings.defaults.dictionary(forKey: Self.keptModelsKey)?[store.url.path] as? String
        return kept != renderer.profile.judgeableKeys.joined(separator: " ")
    }

    /// 保留旧版本成品：同一本书、同一模型版本不再提示。
    func keepModelUpdate() {
        guard let renderer, let store = project else { return }
        var kept = settings.defaults.dictionary(forKey: Self.keptModelsKey) ?? [:]
        kept[store.url.path] = renderer.profile.judgeableKeys.joined(separator: " ")
        settings.defaults.set(kept, forKey: Self.keptModelsKey)
        renderer.outdatedLines = 0
    }

    /// “模型版本已更新”横幅的“重做”：按现在的设置预览，确认后可撤销。
    func previewOutdatedRedo() async { await previewSettings { _ in } }

    /// 确认框打开、切换正在应用时，受影响的云端句先不合成，免得为马上作废的声音付费。
    /// 本机句照常；只扣住句子，不动暂停状态。
    func holdSwitchedCloudLines() {
        if let pendingVoiceSwitch {
            renderer?.holdCloud(pendingVoiceSwitch.plan.segmentIds)
        } else if !committingSwitch {
            renderer?.holdCloud([])
        }
    }

    /// 用户在确认框里点了应用。确认框会先关掉，所以要同步记下“正在应用”。
    func confirmSwitch(_ item: PendingVoiceSwitch, keep: Bool = false) {
        committingSwitch = true
        Task {
            // commitSwitch 提前拒绝时也要放开
            defer { finishCommitting() }
            do { try await commitSwitch(item, keep: keep) }
            catch { voiceFailure = error.localizedDescription }
        }
    }

    private func finishCommitting() {
        committingSwitch = false
        holdSwitchedCloudLines()
    }

    func commitSwitch(_ pending: PendingVoiceSwitch, keep: Bool = false) async throws {
        guard !switchingVoice, project === pending.store, let renderer,
              pending.price == settings.volcPriceMicro, pending.fallback == pending.store.voiceID,
              pending.previous == VoiceSettings(settings), pending.libraryVersion == voiceLibraryVersion,
              pending.onlyLocal == voicesLocalOnly, !keep || pending.proposed != nil else {
            throw StudioFailure("声音、项目或设置已改变，请重新预览。")
        }
        switchingVoice = true
        committingSwitch = true
        defer {
            switchingVoice = false
            finishCommitting()
        }
        pendingVoiceSwitch = nil
        player?.stop()
        voicePreview.stop()
        preview.stop()
        let store = pending.store
        var history: SettingsStep?
        if var next = pending.proposed {
            next.keep = keep
            if let from = pending.previous.encoded, let to = next.encoded { history = SettingsStep(from: from, to: to) }
        }
        let step = history
        var tooLarge = false
        let ok = await renderer.changeBindings { [self] in
            guard project === store else { throw StudioFailure("项目已关闭。") }
            let book = store.project
            let outcome = try await Task.detached { () -> VoiceSwitchOutcome? in
                for id in Set(pending.cloneIDs) { _ = try VoiceVault.shared.reference(for: id) }
                guard !keep && pending.plan.changed else { return nil }
                return try book.applyVoiceSwitch(plan: pending.plan, settings: step, allowPermanent: pending.permanent)
            }.value
            let previous = pending.proposed == nil ? nil : pending.previous
            switch outcome {
            case .tooLargeToUndo:
                tooLarge = true
                return nil
            case .appliedWithoutUndo: lastVoiceSwitch = nil
            case let .applied(revision): lastVoiceSwitch = VoiceUndo(revision: revision, settings: previous)
            case nil: lastVoiceSwitch = VoiceUndo(revision: nil, settings: previous)
            }
            if var proposed = pending.proposed {
                proposed.keep = keep
                await proposed.apply(self)
                return settings.renderProfile
            }
            return nil
        }
        guard ok else { throw StudioFailure(store.banner ?? "切换失败，请重新预览。") }
        if tooLarge {
            var again = pending
            again.permanent = true
            pendingVoiceSwitch = again
            return
        }
        afterEdit()
    }

    /// 从 ⌘Z 或精修历史撤销 / 重做“切换模型档位”时，把档位设置一起还原（渲染器停着时调用）。
    func restoreVoiceSettings(_ step: SettingsStep) async -> RenderProfile? {
        guard let from = VoiceSettings(encoded: step.from), let to = VoiceSettings(encoded: step.to) else { return nil }
        lastVoiceSwitch = nil
        let current = VoiceSettings(settings)
        var next = current.replaying(from: from, to: to)
        if next.modelsDirectory != current.modelsDirectory {
            // 工程可能换了机器，或外置盘没挂：不能切到一个读不到的目录
            let root = next.config(settings.serviceConfig).modelsRoot
            let answered = await ModelSnapshots.shared.resolve(root)
            if !answered || ModelSnapshots.shared.known(root)?.isEmpty != false {
                next.modelsDirectory = current.modelsDirectory
                voiceFailure = "原来的模型目录现在读不到，模型目录没有切回；其他档位设置已还原。"
            }
        }
        guard next != current else { return nil }
        await next.apply(self)
        return settings.renderProfile
    }

    func undoVoiceSwitch() async {
        guard !switchingVoice, let lastVoiceSwitch, let store = project, let renderer else { return }
        switchingVoice = true
        defer { switchingVoice = false }
        player?.stop()
        voicePreview.stop()
        preview.stop()
        let ok = await renderer.changeBindings { [self] in
            if let revision = lastVoiceSwitch.revision {
                let book = store.project
                try await Task.detached { try book.replayEdit(revision: revision, redo: false) }.value
            }
            if let old = lastVoiceSwitch.settings {
                await old.apply(self)
                return settings.renderProfile
            }
            return nil
        }
        if ok { self.lastVoiceSwitch = nil; afterEdit() }
        else { voiceFailure = store.banner ?? "项目已改变，请从精修历史撤销。" }
    }
}

extension View {
    @MainActor func voiceSwitchAlert(_ model: AppModel) -> some View {
        let pending = Binding(get: { model.pendingVoiceSwitch != nil },
                              set: { if !$0 { model.pendingVoiceSwitch = nil } })
        let failure = Binding(get: { model.voiceFailure != nil },
                              set: { if !$0 { model.voiceFailure = nil } })
        return alert("确认切换范围", isPresented: pending, presenting: model.pendingVoiceSwitch) { item in
            Button(item.permanent ? "仍然应用（不能撤销）" : item.proposed == nil ? "应用" : "按新模型重算",
                   role: item.permanent ? .destructive : nil) {
                model.confirmSwitch(item)
            }
            if item.proposed != nil {
                Button("切换并保留已有成品") {
                    model.confirmSwitch(item, keep: true)
                }
            }
            Button("取消", role: .cancel) {}
        } message: { item in Text(item.summary) }
        .alert("声音操作提示", isPresented: failure) { Button("好", role: .cancel) {} }
        message: { Text(model.voiceFailure ?? "") }
    }
}
