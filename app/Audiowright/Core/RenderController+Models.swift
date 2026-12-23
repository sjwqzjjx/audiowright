// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import AWInferenceProtocol
import Foundation

extension RenderProfile {
    /// 已确认快照的档位，只有它们能用来判断旧成品该不该重做。
    var judgeableKeys: [String] { [modelID, base].filter(canJudge).map(key) }
}

/// 模型目录与渲染器：启动、换档位前在后台限时读快照；读不到时保留成品，读到后自动换上。
extension RenderController {
    /// 目标档位配上最新快照。目录没响应时先用已知的，另外等它返回后再核对一次。
    func resolveModels() async -> RenderProfile {
        let wanted = desiredProfile
        let (target, stalled) = await wanted.resolved()
        // 等待期间又改了设置：后面排着的请求会用新的值
        if desiredProfile == wanted { desiredProfile = target }
        modelNotice = stalled ? "模型目录没有响应，外置盘可能正在唤醒或已卡住。已有成品不受影响，读到后自动继续。" : nil
        if stalled, let root = wanted.root { watchModels(root) }
        return target
    }

    private func watchModels(_ root: String) {
        guard !waitingForModels else { return }
        waitingForModels = true
        Task { [weak self] in
            await ModelSnapshots.shared.settled(root)
            guard let self else { return }
            waitingForModels = false
            guard !closed else { return }
            await start()
        }
    }

    /// 模型相同、快照不同的成品数。只提示，不作废。
    func countOutdated(_ target: RenderProfile) async {
        let project = store.project
        let keys = target.judgeableKeys
        outdatedLines = await Task.detached {
            keys.reduce(UInt32(0)) { $0 + ((try? project.outdatedCount(modelProfile: $1)) ?? 0) }
        }.value
    }

    /// 下一步撤销 / 重做绑定的偏好。读不到时由随后的 replayEdit 报错。
    func replayStep(revision: Int64, redo: Bool) async -> SettingsStep? {
        let project = store.project
        return await Task.detached { try? project.replaySettings(revision: revision, redo: redo) }.value
    }
}
