// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 首次把选角内容发往某主机前的确认：说明发什么、发到哪（只显示主机名）。
struct CastingConsentModal: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let host: String

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 10) {
                AWIcon("cloud-engine", size: 20).foregroundStyle(p.glyph)
                    .frame(width: 40, height: 40).background(RoundedRectangle(cornerRadius: 10).fill(p.glyphFill))
                VStack(alignment: .leading, spacing: 2) {
                    Text("把这本书发往 \(host) 选角？").font(.system(size: 15, weight: .semibold))
                    Text("本书第一次使用这个地址").font(.system(size: 12)).foregroundStyle(p.text3)
                }
            }
            VStack(alignment: .leading, spacing: 6) {
                bullet("会发送：书的正文（分批发送，每批一段，含旁白和台词），以及已识别的角色名单。")
                bullet("不会发送：书名、作者、文件路径、你的其他书。")
                bullet("用途：识别每句台词是谁说的、带什么情绪。服务方如何保存数据以它的条款为准。")
                bullet("这本书以后发往同一地址不再询问；地址换了会再问一次。")
            }
            HStack {
                Button("改用本机模型") {
                    model.castingConsentHost = nil
                    model.settings.castingEngine = CastingEngineChoice.local.rawValue
                }
                .buttonStyle(QuietButtonStyle())
                Spacer()
                Button("取消") { model.castingConsentHost = nil }.buttonStyle(GhostButtonStyle())
                Button("同意并开始") { Task { await model.confirmCastingConsent() } }.buttonStyle(PrimaryButtonStyle())
            }
        }
        .padding(22).frame(width: 480)
    }

    private func bullet(_ text: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            Text("·").foregroundStyle(p.text3)
            Text(text).font(.system(size: 12.5)).foregroundStyle(p.text2).fixedSize(horizontal: false, vertical: true)
        }
    }
}

/// “生成有声书”前的云端费用确认。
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
                    row("本书花费上限", formatMicroYuan(microYuan: limit))
                }
            }
            .padding(12)
            .background(RoundedRectangle(cornerRadius: 10).fill(p.card))
            Text("按单价 \(Format.yuan(micro: model.settings.volcPriceMicro)) 元 / 万字符估算，是上限估计（已合成过的不再收费），以火山引擎账单为准。")
                .font(.system(size: 11.5)).foregroundStyle(p.text3).fixedSize(horizontal: false, vertical: true)
            HStack {
                Button("换成本机声音") {
                    model.costConfirm = nil
                    Task {
                        await model.replaceCloudVoices()
                        await model.renderer?.enqueueBook()
                    }
                }
                .buttonStyle(QuietButtonStyle())
                Spacer()
                Button("取消") { model.costConfirm = nil }.buttonStyle(GhostButtonStyle())
                Button("开始生成") { Task { await model.confirmCost() } }.buttonStyle(PrimaryButtonStyle())
            }
        }
        .padding(22).frame(width: 440)
    }

    private func row(_ title: String, _ value: String, strong: Bool = false) -> some View {
        HStack {
            Text(title).font(.system(size: 12.5)).foregroundStyle(p.text2)
            Spacer()
            Text(value).font(.system(size: strong ? 15 : 12.5, weight: strong ? .semibold : .regular).monospacedDigit())
        }
    }
}
