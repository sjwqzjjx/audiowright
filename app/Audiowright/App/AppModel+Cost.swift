// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

/// 确认云端费用之后要做的事。
enum CostConfirmAction: Equatable {
    case generateBook, exportRange([Int64]?), resume
    /// 选角审核应用后自动整书合成：不是用户当场点的合成，用户自己的暂停保留。
    case generateAfterCasting
}

/// 云端费用闸门（设计 §6）。
///
/// 每本书的上限存在书里，只代表“用户确认过的额度”：打开书时最多等于已花（额度为零），
/// 设置里的“每本书花费上限”只会把它压低，不会自动抬高。任何让云端句开始合成的路径
/// （生成有声书、续跑、补配凭据、关掉只用本机、导出范围、试听、改声音后重做当前章）
/// 都先撞上这个额度：渲染器暂停并报“到上限”，横幅请用户查看费用。确认后额度 = 已花 + 预计，
/// 且不超过设置里的上限。
extension AppModel {
    /// “生成有声书”。
    func generateBook() async { await withCostConfirm(.generateBook) }

    /// 横幅“查看费用”：确认后继续渲染。
    func reviewCostToResume() async { await withCostConfirm(.resume) }

    /// 云端可用且确认过的额度不够时先弹费用确认，否则直接做。
    func withCostConfirm(_ action: CostConfirmAction) async {
        // 已经有一个确认在等用户：不让后到的入口覆盖它的动作和估算
        guard let store = project, renderer != nil, costConfirm == nil else { return }
        if settings.cloudUsable(secrets: credentials) {
            let project = store.project
            let voice = store.voiceID
            let price = settings.volcPriceMicro
            do {
                let (estimate, spend) = try await Task.detached {
                    (try project.estimateCloudCost(voiceIdDefault: voice, priceMicroYuanPer10kChars: price),
                     try project.cloudSpend())
                }.value
                guard project === self.project?.project, costConfirm == nil else { return }
                let allowance = (spend.limitMicroYuan ?? 0).subtractingReportingOverflow(spend.spentMicroYuan)
                let covered = !allowance.overflow && allowance.partialValue >= estimate.costMicroYuan
                if estimate.segments > 0, !covered {
                    guard costConfirm == nil else { return }
                    costConfirmAction = action
                    costConfirm = estimate
                    return
                }
            } catch {
                store.banner = "估算云端费用失败：\(CoreErrorText.message(error))"
                return
            }
        }
        await perform(action)
    }

    /// 确认：本书额度 = 已花 + 预计（不超过设置里的每本书上限），然后做确认前要做的事。
    func confirmCost() async {
        guard let estimate = costConfirm, let store = project else { return }
        costConfirm = nil
        let action = costConfirmAction
        let cap = settings.cloudSpendLimitMicro
        let cost = estimate.costMicroYuan
        let written: Bool? = await store.write { p in
            let spent = try p.cloudSpend().spentMicroYuan
            let target = spent.addingReportingOverflow(cost)
            let wanted = target.overflow ? UInt64.max : target.partialValue
            try p.setCloudSpendLimit(limitMicroYuan: cap.map { min($0, wanted) } ?? wanted)
            return true
        }
        guard written != nil, project === store else { return }
        await perform(action)
    }

    /// 费用确认里的“换成本机声音”：换完再做确认前要做的事（换声音已经重启了渲染器，继续不用再做）。
    func replaceCloudVoicesThenContinue() async {
        let action = costConfirmAction
        guard let store = project else { return }
        await replaceCloudVoices()
        if action != .resume, project === store { await perform(action) }
    }

    /// 做确认前要做的事。渲染器之前撞上了额度（打开书时没做完的队列就会撞上）：额度已够，一并恢复，横幅随之消失。
    private func perform(_ action: CostConfirmAction) async {
        // 刚导入停着没合成：用户明确要求合成，就从这里开始
        if renderer?.pausedAfterImport == true { renderer?.resumeQueue() }
        switch action {
        case .generateBook: await renderer?.enqueueBook()
        case .generateAfterCasting: await renderer?.enqueueBook(resuming: false)
        case .exportRange(let volumes): await enqueueExportRange(volumes)
        case .resume: break
        }
        if let renderer, renderer.spendLimitMessage != nil { renderer.resumeAfterSpendLimit() }
    }

    /// 横幅：到上限只是因为还没确认费用（本书额度低于设置里的上限）。
    var spendNeedsConfirm: Bool {
        guard let limit = renderer?.spendLimitMicro, let cap = settings.cloudSpendLimitMicro else { return false }
        return limit < cap
    }

    // MARK: - 云端设置

    /// 云端设置改了：本书额度按新上限压低，渲染器按新选项重启。不会自动继续：
    /// 重启后要花钱的句子照样先停在费用确认前。
    func applyCloudSettings() async {
        var limited = true
        if let store = project { limited = await applySpendLimit(to: store) }
        await renderer?.apply(cloud: cloudOptions(spendLimitWritten: limited))
    }

    /// 渲染器的云端选项。书里的额度没写成功时不带云端（旧书的额度为空，Rust 会当作不限）。
    func cloudOptions(spendLimitWritten: Bool) -> CloudRenderOptions {
        let options = settings.cloudRenderOptions(secrets: credentials)
        guard spendLimitWritten else {
            return CloudRenderOptions(volc: nil, localOnly: options.localOnly,
                                      priceMicroYuanPer10kChars: options.priceMicroYuanPer10kChars)
        }
        return options
    }

    /// 本书额度 = min(书里已确认的额度, 设置里的上限)；书里还没有时等于已花（额度为零）。返回是否写成。
    @discardableResult
    func applySpendLimit(to store: ProjectStore) async -> Bool {
        let cap = settings.cloudSpendLimitMicro
        let done: Bool? = await store.write { p in
            let spend = try p.cloudSpend()
            let current = spend.limitMicroYuan ?? spend.spentMicroYuan
            let limit = min(current, cap ?? spend.spentMicroYuan)
            if spend.limitMicroYuan != limit { try p.setCloudSpendLimit(limitMicroYuan: limit) }
            return true
        }
        return done == true
    }
}
