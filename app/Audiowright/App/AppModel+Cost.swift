// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

/// 确认云端费用之后要做的事。
enum CostConfirmAction: Equatable {
    case generateBook, exportRange, resume
}

/// 云端费用闸门（设计 §6）。
///
/// 每本书的上限存在书里，只代表“用户确认过的额度”：打开书时最多等于已花（额度为零），
/// 设置里的“每本书花费上限”只会把它压低，不会自动抬高。任何让云端句开始合成的路径
/// （生成有声书、续跑、补配凭据、关掉只用本机、导出范围、试听、改声音后当前章自动合成）
/// 都先撞上这个额度：渲染器暂停并报“到上限”，横幅请用户查看费用。确认后额度 = 已花 + 预计，
/// 且不超过设置里的上限。
extension AppModel {
    /// “生成有声书”。
    func generateBook() async { await withCostConfirm(.generateBook) }

    /// 横幅“查看费用”：确认后继续渲染。
    func reviewCostToResume() async { await withCostConfirm(.resume) }

    /// 云端可用且确认过的额度不够时先弹费用确认，否则直接做。
    func withCostConfirm(_ action: CostConfirmAction) async {
        guard let store = project, renderer != nil else { return }
        if settings.cloudUsable(secrets: credentials) {
            let project = store.project
            let voice = store.voiceID
            let price = settings.volcPriceMicro
            do {
                let (estimate, spend) = try await Task.detached {
                    (try project.estimateCloudCost(voiceIdDefault: voice, priceMicroYuanPer10kChars: price),
                     try project.cloudSpend())
                }.value
                let allowance = (spend.limitMicroYuan ?? 0).subtractingReportingOverflow(spend.spentMicroYuan)
                let covered = !allowance.overflow && allowance.partialValue >= estimate.costMicroYuan
                if estimate.segments > 0, !covered {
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
        let cap = settings.cloudSpendLimitMicro
        let cost = estimate.costMicroYuan
        let written: Bool? = await store.write { p in
            let spent = try p.cloudSpend().spentMicroYuan
            let target = spent.addingReportingOverflow(cost)
            let wanted = target.overflow ? UInt64.max : target.partialValue
            try p.setCloudSpendLimit(limitMicroYuan: cap.map { min($0, wanted) } ?? wanted)
            return true
        }
        guard written != nil else { return }
        await perform(costConfirmAction)
    }

    /// 费用确认里的“换成本机声音”：换完再做确认前要做的事（换声音已经重启了渲染器，继续不用再做）。
    func replaceCloudVoicesThenContinue() async {
        await replaceCloudVoices()
        if costConfirmAction != .resume { await perform(costConfirmAction) }
    }

    private func perform(_ action: CostConfirmAction) async {
        switch action {
        case .generateBook: await renderer?.enqueueBook()
        case .exportRange: await enqueueExportRange()
        case .resume: renderer?.resumeAfterSpendLimit()
        }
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
        if let store = project { await applySpendLimit(to: store) }
        await renderer?.apply(cloud: settings.cloudRenderOptions(secrets: credentials))
    }

    /// 本书额度 = min(书里已确认的额度, 设置里的上限)；书里还没有时等于已花（额度为零）。
    func applySpendLimit(to store: ProjectStore) async {
        let cap = settings.cloudSpendLimitMicro
        await store.write { p in
            let spend = try p.cloudSpend()
            let current = spend.limitMicroYuan ?? spend.spentMicroYuan
            let limit = min(current, cap ?? spend.spentMicroYuan)
            if spend.limitMicroYuan != limit { try p.setCloudSpendLimit(limitMicroYuan: limit) }
        }
    }
}
