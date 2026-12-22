// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

/// 云端声音被拦下：渲染已暂停，等用户“换成本机声音”或“去设置”。
struct CloudBlock: Equatable {
    let segments: UInt32
    let message: String
}

/// 渲染器的提示类事件（云端被拦、花费到上限、卡住）与“换成本机声音”。
extension RenderController {
    func handleAlert(_ event: CoreEvent) {
        switch event {
        case let .cloudVoiceBlocked(segments, message):
            cloudBlock = CloudBlock(segments: segments, message: message)
            pauseForAlert()
        case let .cloudSpendLimitReached(_, limit, message):
            spendLimitMessage = message
            spendLimitMicro = limit
            pauseForAlert()
        case let .renderStalled(sinceMs):
            stalledSinceMs = sinceMs
        case .segmentReady, .segmentRenderFailed:
            if stalledSinceMs != nil { stalledSinceMs = nil }
        default:
            break
        }
    }

    /// 渲染器已经自己暂停了：状态跟着显示“已暂停”。启动窗口里（状态还是“已停止”，渲染器甚至还没赋值）
    /// 也一样：事件已按代次确认来自当前渲染器，launch 看到已暂停就不再改回合成中。
    private func pauseForAlert() {
        guard state == .running || state == .idle || state == .stopped else { return }
        state = .paused
        pausedForAlert = true
    }

    func clearAlerts() {
        pausedForAlert = false
        cloudBlock = nil
        spendLimitMessage = nil
        spendLimitMicro = nil
        stalledSinceMs = nil
        cloudPausedMessage = nil
    }

    /// 横幅上的按钮：清掉云端暂停。核心只有一个 `resume`（同时清掉云端暂停和退避、也放开整体暂停），
    /// 没有只恢复云端的接口。所以整体已暂停（手动暂停或其他提示）时只清掉提示、不调 resume：
    /// 暂停期间什么都不合成，之后用户点“继续渲染”时核心的 resume 会一并恢复云端。
    /// 选角挡着时 `resume` 不动作，提示保留，选角结束后的继续会一并放开云端。
    func resumeCloud() {
        if state == .paused {
            cloudPausedMessage = nil
            return
        }
        resume()
    }

    /// 云端横幅按钮的文字：整体已暂停时只是清除提示。
    var cloudResumeTitle: String { state == .paused ? "清除提示" : "继续" }

    var cloudResumeHelp: String {
        if let reason = resumeBlockedReason, state != .paused { return reason }
        return state == .paused ? "合成已暂停：只清掉这条提示，点“继续渲染”时云端会一并恢复"
                                : "清掉云端暂停，云端句子接着合成"
    }

    /// 提高了上限（确认了费用）之后继续。
    /// 选角保持期间不能马上继续：记为“选角结束后继续”。
    func resumeAfterSpendLimit() {
        spendLimitMessage = nil
        spendLimitMicro = nil
        if isHeldForCasting {
            pausedForCasting = true
            return
        }
        resume()
    }

    /// 本书用到的云端声音逐个换成相近的本机声音（同性别、同年龄段优先，书的语言优先），再重启渲染器。
    /// 返回置过时的句数；失败时写 lastError。
    @discardableResult
    func replaceCloudVoicesWithLocal() async -> UInt32 {
        let project = store.project
        let language = store.summary.language
        do {
            let changed = try await Task.detached { () throws -> UInt32 in
                var total: UInt32 = 0
                for from in try project.cloudVoicesInUse() {
                    total += try project.replaceVoice(from: from, to: Self.localSubstitute(for: from, language: language))
                }
                return total
            }.value
            await store.reloadVoiceAndCharacters()
            await restart(clearingAlerts: true)
            await store.refreshAfterStaleChange()
            return changed
        } catch {
            lastError = "没能换成本机声音：\(CoreErrorText.message(error))"
            return 0
        }
    }

    /// 和云端声音最接近的本机声音。
    nonisolated static func localSubstitute(for cloudID: String, language: String) -> String {
        let catalog = voiceCatalog()
        let local = catalog.filter { $0.engine == .local }
        guard let source = catalog.first(where: { $0.id == cloudID }) else { return VoiceCatalog.defaultID }
        let sameLang = local.filter { $0.languages.first == language }
        let pool = sameLang.isEmpty ? local : sameLang
        let pick = pool.first { $0.gender == source.gender && $0.age == source.age }
            ?? pool.first { $0.gender == source.gender }
            ?? pool.first
        return pick?.id ?? VoiceCatalog.defaultID
    }
}
