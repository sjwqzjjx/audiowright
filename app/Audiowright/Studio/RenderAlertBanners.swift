// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 渲染暂停类横幅：云端声音被拦、花费到上限、云端暂停（本机照常）、合成卡住。不能关，只能按按钮处理。
struct RenderAlertBanners: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        if let renderer = model.renderer {
            VStack(spacing: 8) {
                if let block = renderer.cloudBlock {
                    ActionBanner(icon: "cloud-engine", text: Self.blockedText(block, localOnly: model.settings.localOnly)) {
                        Button("换成本机声音") { Task { await model.replaceCloudVoices() } }
                            .buttonStyle(PrimaryButtonStyle(height: 28))
                            .help("把本书用到的云端声音换成相近的本机声音，然后接着合成")
                        Button("去设置") { model.openSettings(.cloud) }.buttonStyle(GhostButtonStyle(height: 28))
                    }
                }
                if renderer.spendLimitMessage != nil {
                    if model.spendNeedsConfirm {
                        ActionBanner(icon: "cloud-engine", text: "有句子要用云端声音合成，费用还没确认，合成已暂停。") {
                            Button("查看费用") { Task { await model.reviewCostToResume() } }
                                .buttonStyle(PrimaryButtonStyle(height: 28))
                                .help("先看预计费用，确认后接着合成")
                            Button("换成本机声音") { Task { await model.replaceCloudVoices() } }
                                .buttonStyle(GhostButtonStyle(height: 28))
                        }
                    } else {
                        ActionBanner(icon: "status-needs-review", text: Self.limitText(renderer.spendLimitMicro)) {
                            Button("去设置") { model.openSettings(.cloud) }.buttonStyle(GhostButtonStyle(height: 28))
                                .help("在设置 › 云端引擎里提高每本书上限，回来点“查看费用”确认后继续")
                        }
                    }
                }
                if let message = renderer.cloudPausedMessage {
                    ActionBanner(icon: "cloud-engine", text: message) {
                        Button(renderer.cloudResumeTitle) { renderer.resumeCloud() }
                            .buttonStyle(PrimaryButtonStyle(height: 28))
                            .disabled(renderer.state != .paused && renderer.resumeBlockedReason != nil)
                            .help(renderer.cloudResumeHelp)
                        Button("去设置") { model.openSettings(.cloud) }.buttonStyle(GhostButtonStyle(height: 28))
                    }
                }
                if let notice = renderer.modelNotice {
                    ActionBanner(icon: "status-needs-review", text: notice) {
                        Button("去设置") { model.openSettings(.models) }.buttonStyle(GhostButtonStyle(height: 28))
                    }
                }
                if model.showsModelUpdate {
                    ActionBanner(icon: "status-needs-review", text: Self.outdatedText(renderer.outdatedLines)) {
                        Button("选择重做…") { Task { await model.previewOutdatedRedo() } }
                            .buttonStyle(PrimaryButtonStyle(height: 28))
                            .disabled(model.switchingVoice)
                            .help("先看影响范围，确认后重做；可以撤销")
                        Button("保留成品") { model.keepModelUpdate() }.buttonStyle(GhostButtonStyle(height: 28))
                    }
                }
                if let since = renderer.stalledSinceMs {
                    ActionBanner(icon: "status-needs-review",
                                 text: "合成已经\(Format.duration(ms: since))没有进展，可能卡住了。可以导出诊断包反馈问题（不含书的正文和密钥）。") {
                        Button("导出诊断包") { Task { await model.exportDiagnostics() } }
                            .buttonStyle(GhostButtonStyle(height: 28))
                    }
                }
            }
            .padding(.bottom, renderer.cloudBlock != nil || renderer.spendLimitMessage != nil
                     || renderer.cloudPausedMessage != nil || renderer.stalledSinceMs != nil
                     || renderer.modelNotice != nil || model.showsModelUpdate ? 8 : 0)
        }
    }
}

extension RenderAlertBanners {
    /// 被拦的说明（不用渲染器原文：原文让用户点“继续”，而这里的按钮会自己接着合成）。
    static func blockedText(_ block: CloudBlock, localOnly: Bool) -> String {
        let reason = localOnly ? "开着“只用本机”" : "云端还没配好（火山引擎凭据或每本书花费上限）"
        return "本书有 \(block.segments) 句用到云端声音，但\(reason)，合成已暂停。"
    }

    static func outdatedText(_ lines: UInt32) -> String {
        "模型版本已更新，本书有 \(lines) 句仍是旧版本合成的，可以照常播放和导出，也可以选择重做。"
    }

    static func limitText(_ limit: UInt64?) -> String {
        let amount = limit.map { "（\(formatMicroYuan(microYuan: $0))）" } ?? ""
        return "本书云端花费已到每本书上限\(amount)，合成已暂停。"
    }
}

/// 带操作按钮的提示横幅（琥珀色描边）。
struct ActionBanner<Actions: View>: View {
    @Environment(\.palette) private var p
    let icon: String
    let text: String
    @ViewBuilder var actions: () -> Actions

    var body: some View {
        HStack(spacing: 10) {
            AWIcon(icon, size: 15).foregroundStyle(p.amber)
            Text(text).font(.system(size: 12.5)).lineLimit(3).fixedSize(horizontal: false, vertical: true)
                .textSelection(.enabled)
            Spacer(minLength: 8)
            actions()
        }
        .padding(.horizontal, 14).padding(.vertical, 8)
        .background(RoundedRectangle(cornerRadius: 10).fill(p.elevated))
        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(p.amber.opacity(0.5)))
    }
}
