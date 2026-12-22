// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation
import Observation

/// 设置里“本书云端用量”的数据：花费、本次渲染统计、待核账记录与核账操作。
/// 从视图里拆出来，便于测试核账流程；项目切换后视图连同它一起销毁。
@MainActor
@Observable
final class CloudUsageModel {
    let store: ProjectStore
    private(set) var spend: CloudSpendInfo?
    private(set) var metrics: CloudRenderMetrics?
    private(set) var pending: [CloudChargeInfo] = []
    private(set) var updating = false
    /// 每次核账后加一：视图据此重启轮询。
    private(set) var revision = 0
    private(set) var warning: String?
    private(set) var readFailed = false
    /// 正在确认的记录（弹出核账确认框）。
    var selected: CloudChargeInfo?

    /// 待核账列表的说明：只有超时、断线等结果不明的请求会出现在这里，主动取消的不会。
    static let pendingNote = "这些请求因超时或断线结果不明，请先核对服务商账单。未决金额占用额度，清零不会解除保护。"
        + "解锁后再次合成可能产生新费用。主动取消的请求已按发出计入花费，不会出现在这里。"

    init(store: ProjectStore) { self.store = store }

    /// 读一次账单和渲染统计。项目已切换或正在核账时丢弃结果。
    func refresh(model: AppModel) async {
        let project = store.project
        let renderer = model.renderer
        let fresh = renderer?.store === store ? await renderer?.cloudMetrics() : nil
        let snapshot = await Task.detached {
            try? (project.cloudSpend(), project.pendingCloudCharges())
        }.value
        guard !Task.isCancelled, model.project === store, !updating else { return }
        metrics = renderer === model.renderer ? fresh : nil
        guard let snapshot else {
            spend = nil
            pending = []
            selected = nil
            readFailed = true
            return
        }
        readFailed = false
        spend = snapshot.0
        pending = snapshot.1
    }

    /// 用户核对过服务账单：入账（charged）或确认未扣款，解除这条记录的保护，然后立刻刷新一次。
    func resolve(_ item: CloudChargeInfo, charged: Bool, model: AppModel) async {
        guard model.project === store, !updating else { return }
        updating = true
        let done = await store.write { project in
            try project.resolveCloudCharge(id: item.id, charged: charged)
            return true
        }
        updating = false
        revision += 1
        guard model.project === store else { return }
        warning = done == true ? nil : "核账失败，请刷新并核对这笔记录是否已处理。"
        await refresh(model: model)
    }
}
