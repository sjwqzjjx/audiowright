// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 设置 · 关于：名称、版本（取 Bundle）、许可、致谢。
struct AboutSettings: View {
    @Environment(\.palette) private var p

    private var version: String {
        let info = Bundle.main.infoDictionary
        let short = info?["CFBundleShortVersionString"] as? String ?? "0.0"
        let build = info?["CFBundleVersion"] as? String ?? "0"
        return "版本 \(short)（\(build)）"
    }

    var body: some View {
        VStack(spacing: 10) {
            AppLogo(size: 72)
            Text("声剧坊 Audiowright").font(.system(size: 20, weight: .semibold))
            Text(version).font(.system(size: 12.5)).foregroundStyle(p.text2)
            Text("开源 macOS 有声书制作工具 · Apache-2.0").font(.system(size: 12.5)).foregroundStyle(p.text2)
        }
        .frame(maxWidth: .infinity).padding(.vertical, 14)
        SettingsSection(title: "致谢") {
            Text("语音合成：Qwen3-TTS（本机 MLX 推理）\n图标：声剧坊图标包 v2")
                .font(.system(size: 12.5)).foregroundStyle(p.text2).lineSpacing(4)
        }
    }
}
