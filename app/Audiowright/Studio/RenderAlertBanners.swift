// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 渲染暂停类横幅：云端声音被拦、花费到上限、合成卡住。不能关，只能按按钮处理。
struct RenderAlertBanners: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        if let renderer = model.renderer {
            VStack(spacing: 8) {
                if let block = renderer.cloudBlock {
                    ActionBanner(icon: "cloud-engine", text: "\(block.message)（\(block.segments) 句在等）") {
                        Button("换成本机声音") { Task { await model.replaceCloudVoices() } }
                            .buttonStyle(PrimaryButtonStyle(height: 28))
                            .help("把本书用到的云端声音换成相近的本机声音，然后接着合成")
                        Button("去设置") { model.openSettings(.cloud) }.buttonStyle(GhostButtonStyle(height: 28))
                    }
                }
                if let message = renderer.spendLimitMessage {
                    ActionBanner(icon: "status-needs-review", text: message) {
                        Button("去设置") { model.openSettings(.cloud) }.buttonStyle(GhostButtonStyle(height: 28))
                            .help("在设置 › 云端引擎里提高上限，保存后自动继续")
                    }
                }
                if let since = renderer.stalledSinceMs {
                    ActionBanner(icon: "status-needs-review",
                                 text: "合成已经 \(Format.duration(ms: since)) 没有进展，可能卡住了。可以导出诊断包反馈问题（不含书的正文和密钥）。") {
                        Button("导出诊断包") { Task { await model.exportDiagnostics() } }
                            .buttonStyle(GhostButtonStyle(height: 28))
                    }
                }
            }
            .padding(.bottom, renderer.cloudBlock != nil || renderer.spendLimitMessage != nil
                     || renderer.stalledSinceMs != nil ? 8 : 0)
        }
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
