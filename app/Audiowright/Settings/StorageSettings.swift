// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 设置 · 存放位置：新项目默认目录、模型目录。
struct StorageSettings: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p

    var body: some View {
        let settings = model.settings
        SettingsSection(title: "项目", note: "导入新书时默认存到这里（每本书一个 .awproj 文件夹）。已有项目不会被移动。") {
            PathRow(path: settings.projectsDirectory.path) { settings.projectsDirectory = $0 }
        }
        SettingsSection(title: "模型", note: "Qwen3-TTS 模型文件夹所在的目录，可以放在外置盘。") {
            PathRow(path: settings.serviceConfig.modelsRoot) { url in
                settings.modelsDirectory = url.path
                Task { await model.applyRenderSettings() }
            }
            if settings.modelsDirectory != nil {
                Button("恢复默认目录") {
                    settings.modelsDirectory = nil
                    Task { await model.applyRenderSettings() }
                }
                .buttonStyle(.plain).font(.system(size: 12, weight: .medium)).foregroundStyle(p.accent)
            }
        }
        SettingsSection(title: "缓存", note: "已合成的句子按内容存放在各项目文件夹的 cache 里，改了哪句只重合成哪句。") {
            Text("缓存跟着项目走：删除项目文件夹即可释放空间。").font(.system(size: 12.5)).foregroundStyle(p.text2)
        }
    }
}
