// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 设置 · 云端引擎：后续版本提供。
struct CloudSettings: View {
    @Environment(\.palette) private var p

    var body: some View {
        SettingsSection(title: "云端引擎") {
            HStack(alignment: .top, spacing: 12) {
                AWIcon("cloud-engine", size: 22).foregroundStyle(p.glyph)
                    .frame(width: 44, height: 44)
                    .background(RoundedRectangle(cornerRadius: 12).fill(p.glyphFill))
                VStack(alignment: .leading, spacing: 4) {
                    Text("后续版本提供").font(.system(size: 14, weight: .semibold))
                    Text("现在所有合成都在本机完成，文字不会离开这台电脑。之后会加入可选的云端语音合成（需要自己的 API Key），用于本机内存不够或想要更多声音的情况。")
                        .font(.system(size: 12.5)).foregroundStyle(p.text2).fixedSize(horizontal: false, vertical: true)
                }
            }
        }
    }
}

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
