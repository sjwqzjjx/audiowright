// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWInference
import AWInferenceProtocol
import SwiftUI

/// 设置 · 模型：模型目录、已安装模型、最多同时合成、推理内存上限（实时显示会用哪个模型、几条通道）。
/// 改动后推给推理服务，并按新档位重启渲染器。
struct ModelSettings: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    @State private var draftMB: Double?

    private var settings: AppSettings { model.settings }
    private var config: ServiceConfig { settings.serviceConfig }
    private var catalog: ModelCatalog { ModelCatalog(root: URL(fileURLWithPath: config.modelsRoot)) }

    private static let models: [(id: ModelID, name: String, note: String)] = [
        (.qwen3CustomVoice0_6B, "Qwen3-TTS 0.6B", "轻量 · 8 GB 机器也能跑"),
        (.qwen3CustomVoice1_7B, "Qwen3-TTS 1.7B", "高质量 · 推荐 16 GB 以上"),
    ]

    private var maxMB: Int {
        let physical = Int(ProcessInfo.processInfo.physicalMemory / 1_048_576)
        return max(InferenceSettings.minimumMemoryLimitMB, physical * 3 / 4 / 512 * 512)
    }

    var body: some View {
        SettingsSection(title: "模型目录", note: "放 Qwen3-TTS 模型文件夹的地方；用 scripts/fetch-models.sh 下载。") {
            PathRow(path: config.modelsRoot) { url in
                settings.modelsDirectory = url.path
                apply()
            }
        }
        SettingsSection(title: "已安装模型") {
            VStack(spacing: 0) {
                ForEach(Array(Self.models.enumerated()), id: \.offset) { i, m in
                    if i > 0 { Hairline() }
                    row(m)
                }
            }
        }
        SettingsSection(title: "推理内存上限",
                        note: "限制合成时模型最多占用多少内存。8 GB 机器默认 4096 MB，其他机器默认物理内存的一半。") {
            memorySlider
            lanesRow
            planBanner
        }
    }

    private func row(_ m: (id: ModelID, name: String, note: String)) -> some View {
        let installed = catalog.find(m.id) != nil
        return HStack(spacing: 12) {
            AWIcon("waveform-editor", size: 18).foregroundStyle(p.violet)
            VStack(alignment: .leading, spacing: 2) {
                Text(m.name).font(.system(size: 13, weight: .semibold))
                Text(m.note).font(.system(size: 11.5)).foregroundStyle(p.text3)
            }
            Spacer()
            if installed {
                HStack(spacing: 4) { AWIcon("status-done", size: 13); Text("已安装") }
                    .font(.system(size: 12, weight: .medium)).foregroundStyle(p.green)
            } else {
                Text("未安装").font(.system(size: 12, weight: .medium)).foregroundStyle(p.text3)
                    .help("运行 scripts/fetch-models.sh 下载到模型目录")
            }
        }
        .frame(height: 50)
    }

    private var memorySlider: some View {
        let current = Double(config.memoryLimitMB)
        let shown = Int(draftMB ?? current)
        return VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 12) {
                Text("4 GB").font(.system(size: 11.5)).foregroundStyle(p.text3)
                Slider(value: Binding(get: { draftMB ?? current }, set: { draftMB = ($0 / 512).rounded() * 512 }),
                       in: Double(InferenceSettings.minimumMemoryLimitMB)...Double(maxMB)) { editing in
                    if !editing, let value = draftMB {
                        settings.memoryLimitMB = Int(value)
                        draftMB = nil
                        apply()
                    }
                }
                Text("\(maxMB / 1024) GB").font(.system(size: 11.5)).foregroundStyle(p.text3)
                Text("\(shown) MB").font(.system(size: 14, weight: .semibold).monospacedDigit())
                    .frame(width: 92, alignment: .trailing)
            }
            HStack {
                Text("最低 4096 MB：再低连 0.6B 模型都放不下。").font(.system(size: 11.5)).foregroundStyle(p.text3)
                Spacer()
                Button("恢复默认") {
                    settings.memoryLimitMB = nil
                    apply()
                }
                .buttonStyle(.plain).font(.system(size: 12, weight: .medium)).foregroundStyle(p.accent)
                .disabled(settings.memoryLimitMB == nil).opacity(settings.memoryLimitMB == nil ? 0.4 : 1)
            }
        }
    }

    private var lanesRow: some View {
        HStack(spacing: 10) {
            Text("最多同时合成").font(.system(size: 13))
            SegmentPicker(options: Array(1...InferenceSettings.hardMaxLanes),
                          selection: Binding(get: { config.maxLanes }, set: { v in
                              settings.maxLanes = v
                              apply()
                          }),
                          label: { $0 == InferenceSettings.defaultMaxLanes ? "\($0) 推荐" : "\($0)" })
            Spacer()
            Text("2 条性价比最高；再多只快一点、更占内存").font(.system(size: 11.5)).foregroundStyle(p.text3)
        }
    }

    private var planBanner: some View {
        let profile = settings.renderProfile
        let missing = catalog.find(profile.modelID) == nil
        return HStack(spacing: 10) {
            AWIcon(missing ? "status-needs-review" : "render-queue", size: 16).foregroundStyle(missing ? p.amber : p.glyph)
            VStack(alignment: .leading, spacing: 2) {
                Text("将使用 \(profile.summary)").font(.system(size: 13, weight: .semibold))
                Text(missing ? "\(profile.modelName) 还没安装到模型目录，合成会失败；先下载模型或换目录。"
                             : "通道数取“最多同时合成”和内存能放下的较小值。改动后正在合成的句子会重新排队。")
                    .font(.system(size: 11.5)).foregroundStyle(p.text2)
            }
            Spacer()
        }
        .padding(12)
        .background(RoundedRectangle(cornerRadius: 10).fill(missing ? p.amber.opacity(0.1) : p.hover))
    }

    private func apply() {
        Task { await model.applyRenderSettings() }
    }
}
