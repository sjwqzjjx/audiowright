// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 设置 · 存放位置：项目、声音库、素材库、模型的目录，以及缓存。
struct StorageSettings: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p

    var body: some View {
        let settings = model.settings
        SettingsSection(title: "项目", note: "导入新书时默认存到这里（每本书一个 .awproj 文件夹）。更改后已有项目不会被移动。") {
            PathRow(path: settings.projectsDirectory.path) { settings.projectsDirectory = $0 }
        }
        SettingsSection(title: "声音库", note: "下载的内置声音，以及你克隆、设计、导入的声音，所有书共用。可以放在外置盘，但合成时磁盘要接着。"
                        + "更改后已有声音会一起搬过去。") {
            PathRow(path: settings.voiceVault.path) { url in
                Task { await model.changeVoiceVault(to: VoiceVault.location(in: url)) }
            }
            .disabled(model.movingVoices)
            moveStatus(model.movingVoices ? "正在搬移声音库，请不要退出或断开磁盘…" : nil, notice: model.voicesNotice)
            let standard = VoiceVault.location(in: settings.projectsDirectory)
            if !model.movingVoices, settings.voiceVault.path != standard.path {
                restoreButton("搬到项目目录里") { await model.changeVoiceVault(to: standard) }
            }
        }
        SettingsSection(title: "素材库", note: "下载的内置素材，以及素材库页里导入、生成的配乐和音效，所有书共用。可以放在外置盘；全部内置素材约占 "
                        + "\(BuiltinSoundList.size(BuiltinSounds.shared.sounds.reduce(0) { $0 + $1.installedBytes }))。"
                        + "更改后已有素材会一起搬过去。加进书里的素材另存在书的文件夹里，不受影响。") {
            PathRow(path: settings.soundLibrary.path) { url in
                Task { await model.changeSoundLibrary(to: SoundLibrary.location(in: url)) }
            }
            .disabled(model.movingSounds)
            moveStatus(model.movingSounds ? "正在搬移素材库，请不要退出或断开磁盘…" : nil, notice: model.soundsNotice)
            if !model.movingSounds, settings.soundLibrary.path != AppSettings.defaultSoundLibrary.path {
                restoreButton("恢复默认位置") { await model.changeSoundLibrary(to: AppSettings.defaultSoundLibrary) }
            }
        }
        models
        SettingsSection(title: "缓存", note: "已合成的句子按内容存放在各项目文件夹的 cache 里，改了哪句只重合成哪句。"
                        + "换模型档位、换声音、换一版、改字之后，旧的录音不再被用到，可以在这里清理。") {
            CacheCleanupView(cleanup: model.cacheCleanup)
        }
    }

    private var models: some View {
        let settings = model.settings, root = settings.serviceConfig.modelsRoot
        return SettingsSection(title: "模型", note: "本机模型所在的目录，可以放在外置盘，已有的 Hugging Face 缓存可直接复用。"
                               + "更改只是换个地方读取，原来的模型不会被移动。") {
            PathRow(path: root) { url in
                Task { await model.previewSettings { $0.modelsDirectory = url.path } }
            }
            Text(found(ModelSnapshots.shared.known(root)?.count)).font(.system(size: 12.5)).foregroundStyle(p.text2)
            if settings.modelsDirectory != nil {
                restoreButton("恢复默认目录") { await model.previewSettings { $0.modelsDirectory = nil } }
            }
        }
        .task(id: root) { await ModelSnapshots.shared.resolve(root) }
    }

    private func found(_ count: Int?) -> String {
        switch count {
        case nil: "正在读取这个目录…"
        case 0: "这个目录里没有找到朗读模型，可以换个目录，或到“模型”里下载。"
        case let count?: "这个目录里有 \(count) 个朗读模型可用。"
        }
    }

    /// 搬移进度，或上次更改留下的提醒。
    @ViewBuilder private func moveStatus(_ progress: String?, notice: String?) -> some View {
        if let progress {
            HStack(spacing: 8) {
                ProgressView().controlSize(.small)
                Text(progress).font(.system(size: 12.5)).foregroundStyle(p.text2)
            }
        } else if let notice {
            Text(notice).font(.system(size: 12.5)).foregroundStyle(p.amber)
                .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
        }
    }

    private func restoreButton(_ title: String, action: @escaping () async -> Void) -> some View {
        Button(title) { Task { await action() } }
            .buttonStyle(.plain).font(.system(size: 12, weight: .medium)).foregroundStyle(p.accent)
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
