// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 设置 · 存放位置：项目与声音库目录、模型目录。
struct StorageSettings: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p

    var body: some View {
        let settings = model.settings
        SettingsSection(title: "项目", note: "导入新书时默认存到这里（每本书一个 .awproj 文件夹）。"
                        + "声音库也在这里的 VoiceVault 文件夹。更改后声音库会一起搬过去，已有项目不会被移动。") {
            PathRow(path: settings.projectsDirectory.path) { url in
                Task { await model.changeProjectsDirectory(to: url) }
            }
            .disabled(model.movingVoices)
            if model.movingVoices {
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    Text("正在搬移声音库…").font(.system(size: 12.5)).foregroundStyle(p.text2)
                }
            } else if let notice = model.projectsNotice {
                Text(notice).font(.system(size: 12.5)).foregroundStyle(p.amber)
                    .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            }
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
        SettingsSection(title: "缓存", note: "已合成的句子按内容存放在各项目文件夹的 cache 里，改了哪句只重合成哪句。"
                        + "换模型档位、换声音、换一版、改字之后，旧的录音不再被用到，可以在这里清理。") {
            CacheCleanupView(cleanup: model.cacheCleanup)
        }
    }
}

/// 当前项目的缓存占用、可回收大小和“清理缓存”（确认后后台清理）。
private struct CacheCleanupView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let cleanup: CacheCleanup

    var body: some View {
        if let store = model.project {
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 10) {
                    Text("《\(store.summary.title)》").font(.system(size: 12.5, weight: .semibold)).lineLimit(1)
                    if cleanup.isBusy { ProgressView().controlSize(.small) }
                    Text(CacheCleanup.summary(cleanup.phase)).font(.system(size: 12.5).monospacedDigit())
                        .foregroundStyle(failed ? p.red : p.text2).lineLimit(2)
                    Spacer(minLength: 8)
                    Button("重新统计") { Task { await cleanup.measure(store: store) } }
                        .buttonStyle(GhostButtonStyle(height: 28)).disabled(cleanup.isBusy)
                    Button("清理缓存…") { cleanup.askConfirm() }
                        .buttonStyle(GhostButtonStyle(height: 28)).disabled(!canClean)
                }
                if cleanup.confirming, case .measured(let u) = cleanup.phase {
                    HStack(spacing: 10) {
                        Text("将删除 \(u.reclaimableFiles) 个不再使用的缓存文件，释放 \(CacheCleanup.bytes(u.reclaimableBytes))。"
                             + "已合成的句子不受影响，删除后不能恢复。")
                            .font(.system(size: 12.5)).foregroundStyle(p.text).fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 8)
                        Button("取消") { cleanup.cancelConfirm() }.buttonStyle(GhostButtonStyle(height: 28))
                        Button("确认清理") { Task {
                            await cleanup.clean(store: store, renderer: model.renderer)
                        } }
                            .buttonStyle(PrimaryButtonStyle(height: 28))
                    }
                    .padding(10)
                    .background(RoundedRectangle(cornerRadius: 8).fill(p.amber.opacity(0.1)))
                }
            }
            .task(id: store.url) { if cleanup.phase == .idle { await cleanup.measure(store: store) } }
        } else {
            Text("打开一个项目后，可以在这里查看并清理它的缓存。").font(.system(size: 12.5)).foregroundStyle(p.text2)
        }
    }

    private var failed: Bool { if case .failed = cleanup.phase { true } else { false } }

    private var canClean: Bool {
        guard case .measured(let u) = cleanup.phase else { return false }
        return u.reclaimableBytes > 0 && !cleanup.confirming
    }
}
