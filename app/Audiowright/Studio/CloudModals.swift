// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 云端句开始合成前的费用确认（生成有声书、导出范围、横幅“查看费用”）。确认的金额就是本书可花的额度。
struct CostConfirmModal: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let estimate: CloudCostEstimate

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("这本书会用到云端声音").font(.system(size: 15, weight: .semibold))
            VStack(spacing: 8) {
                row("云端合成的句子", "\(estimate.segments) 句")
                row("字数", Format.wan(estimate.chars))
                row("预计费用", formatMicroYuan(microYuan: estimate.costMicroYuan), strong: true)
                if let limit = model.settings.cloudSpendLimitMicro {
                    row("每本书花费上限", formatMicroYuan(microYuan: limit))
                    if estimate.costMicroYuan > limit {
                        Text("预计费用超过每本书上限：合成到上限时会暂停。").font(.system(size: 11.5)).foregroundStyle(p.red)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
            }
            .padding(12)
            .background(RoundedRectangle(cornerRadius: 10).fill(p.card))
            Text("按单价 \(Format.yuan(micro: model.settings.volcPriceMicro)) 元 / 万字符估算，是上限估计（已合成过的不再收费），以火山引擎账单为准。")
                .font(.system(size: 11.5)).foregroundStyle(p.text3).fixedSize(horizontal: false, vertical: true)
            HStack {
                Button("换成本机声音") {
                    model.costConfirm = nil
                    Task { await model.replaceCloudVoicesThenContinue() }
                }
                .buttonStyle(QuietButtonStyle())
                Spacer()
                Button("取消") { model.costConfirm = nil }.buttonStyle(GhostButtonStyle())
                Button(confirmTitle) { Task { await model.confirmCost() } }.buttonStyle(PrimaryButtonStyle())
                    .help("确认后本书最多可花预计费用这么多；超出的部分到时会再停下来问")
            }
        }
        .padding(22).frame(width: 440)
    }

    private var confirmTitle: String {
        switch model.costConfirmAction {
        case .generateBook, .generateAfterCasting: "确认并生成"
        case .exportRange: "确认并合成"
        case .resume: "确认并继续"
        }
    }

    private func row(_ title: String, _ value: String, strong: Bool = false) -> some View {
        HStack {
            Text(title).font(.system(size: 12.5)).foregroundStyle(p.text2)
            Spacer()
            Text(value).font(.system(size: strong ? 15 : 12.5, weight: strong ? .semibold : .regular).monospacedDigit())
        }
    }
}
