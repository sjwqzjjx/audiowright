// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 设置 · 关于：名称、版本（取 Bundle）、许可、致谢。
struct AboutSettings: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p

    private var version: String {
        let info = Bundle.main.infoDictionary
        let short = info?["CFBundleShortVersionString"] as? String ?? "0.0"
        let build = info?["CFBundleVersion"] as? String ?? "0"
        return "版本 \(short)（\(build)）"
    }

    private static let legalFiles: [(title: String, name: String, ext: String?)] = [
        ("本项目许可", "LICENSE", nil), ("版权声明", "NOTICE", nil), ("第三方声明", "ThirdPartyNotices", "txt"),
    ]

    /// LICENSE 没有后缀，直接打开系统不知道用什么程序，统一交给文本编辑。
    private func reveal(_ name: String, _ ext: String?) {
        guard let url = Bundle.main.url(forResource: name, withExtension: ext) else { return }
        NSWorkspace.shared.open([url], withApplicationAt: URL(fileURLWithPath: "/System/Applications/TextEdit.app"),
                                configuration: NSWorkspace.OpenConfiguration())
    }

    var body: some View {
        VStack(spacing: 10) {
            AppLogo(size: 72)
            Text("声剧坊 Audiowright").font(.system(size: 20, weight: .semibold))
            Text(version).font(.system(size: 12.5)).foregroundStyle(p.text2)
            Text("开源 macOS 有声书制作工具 · Apache-2.0").font(.system(size: 12.5)).foregroundStyle(p.text2)
        }
        .frame(maxWidth: .infinity).padding(.vertical, 14)
        SettingsSection(title: "本地示例", note: "用系统语音生成可播放的公版片段，作为新项目打开。编辑重合成需要本机模型。") {
            ReleaseSampleButtons()
        }
        SettingsSection(title: "版本与验证") {
            ReleaseUpdateButton()
            Text("新模型选角与火山 TTS 真实服务均未验证。").font(.caption)
        }
        if let log = model.renderer?.eventLog {
            SettingsSection(title: "本机渲染诊断", note: "调试时记录时间和句章编号，仅保留在当前项目的内存中。关闭即清除调试记录，导出的诊断包只含匿名统计。") {
                SettingsRow(title: "关联句章编号") {
                    Toggle("", isOn: Binding(get: { log.debugEnabled }, set: { log.setDebugEnabled($0) }))
                        .labelsHidden().toggleStyle(AWSwitchStyle())
                }
                if log.debugEnabled {
                    DisclosureGroup("调试记录（\(log.debugLines.count)）") {
                        ScrollView {
                            Text(verbatim: log.debugLines.joined(separator: "\n"))
                                .font(.system(size: 11, design: .monospaced)).textSelection(.enabled)
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }.frame(maxHeight: 140)
                    }
                }
                Button("清除本机渲染记录并关闭调试") { log.clear() }.buttonStyle(GhostButtonStyle())
            }
        }
        SettingsSection(title: "许可", note: "包含所用开源组件、可下载模型和可选工具的许可原文。") {
            HStack {
                ForEach(Self.legalFiles, id: \.name) { file in
                    Button(file.title) { reveal(file.name, file.ext) }.buttonStyle(GhostButtonStyle(height: 28))
                }
            }
        }
        SettingsSection(title: "致谢") {
            Text("语音合成：Qwen3-TTS（本机 MLX 推理）\n图标：声剧坊图标包 v2")
                .font(.system(size: 12.5)).foregroundStyle(p.text2).lineSpacing(4)
        }
    }
}
