// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 只展示发起时的来源、模型和范围，避免设置或当前章节变化后弹窗内容跟着变化。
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
                    Text("确认发送《\(model.castingConsent?.casting.store.summary.title ?? "")》的选角内容？")
                        .font(.system(size: 15, weight: .semibold))
                    Text(model.castingConsent?.endpoint.origin ?? host)
                        .font(.system(size: 12)).foregroundStyle(p.text3).textSelection(.enabled)
                }
            }
            VStack(alignment: .leading, spacing: 6) {
                if let request = model.castingConsent {
                    if let path = URLComponents(string: request.endpoint.baseURL)?.percentEncodedPath, !path.isEmpty {
                        bullet("接口路径：\(path)")
                    }
                    bullet("模型：\(request.endpoint.model)")
                    if request.endpoint.origin?.hasPrefix("http://") == true {
                        Text("此接口使用明文 HTTP，传输内容未加密。").font(.system(size: 12)).foregroundStyle(p.red)
                    }
                    bullet("范围：\(request.rangeLabel)。分批发送正文（含旁白和台词）及已识别的角色名单。")
                }
                bullet("如开启疑点自动复核，每批可能向同一接口追加一次范围内的复核请求。")
                bullet("不会发送：书名、作者、文件路径、你的其他书。")
                bullet("用途：识别每句台词是谁说的、带什么情绪。服务方如何保存数据以它的条款为准。")
                if let request = model.castingConsent, request.scope != .book {
                    bullet("本次只发送上面列出的范围。选择“\(request.onceTitle)”后，下次仍会询问。")
                }
                bullet("选择“整书沿用”后，本机将记住本书的授权。以后按章、全书或续跑都不再询问，换接口或模型会重新确认。")
            }
            HStack {
                Spacer()
                Button("取消") { model.declineCastingConsent() }.buttonStyle(GhostButtonStyle())
                if let request = model.castingConsent {
                    if request.scope == .book {
                        Button("整书沿用并开始") { Task { await model.confirmCastingConsent(id: request.id) } }
                            .buttonStyle(PrimaryButtonStyle())
                    } else {
                        Button("整书沿用") { Task { await model.confirmCastingConsent(id: request.id, rememberForBook: true) } }
                            .buttonStyle(GhostButtonStyle())
                        Button(request.onceTitle) { Task { await model.confirmCastingConsent(id: request.id) } }
                            .buttonStyle(PrimaryButtonStyle())
                    }
                }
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
        case .generateBook: "确认并生成"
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
