// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI
import UniformTypeIdentifiers

/// 设置 · 模型里的下载区。状态在 ReleaseDownloadStore，离开本页不影响下载。
struct ReleaseDownloadPanel: View {
    @Environment(\.palette) private var p
    let root: URL
    let hasChosenRoot: Bool
    /// 用户在下载前新选了模型目录。
    let choseRoot: (URL) -> Void
    @Bindable var store: ReleaseDownloadStore
    @State private var confirmingClean = false

    var body: some View {
        SettingsSection(title: "下载与校验", note: "仅使用随发行版提供或自行核对的 JSON 清单。下载会向所选站点发送模型名称和快照版本。") {
            VStack(alignment: .leading, spacing: 10) {
                Picker("目标模型", selection: $store.selected) {
                    ForEach(ReleaseModelChoice.all, id: \.self) { id in Text(id.rawValue).tag(id) }
                }
                .disabled(store.isRunning)
                .onChange(of: store.selected) { store.loadBundled(); store.refresh(root: root) }
                TextField("HTTPS 镜像地址", text: $store.mirror).disabled(store.isRunning)
                actions
                if let request = store.request { confirmation(request) }
                if store.isRunning {
                    ProgressView(value: store.fraction)
                    Text("可以离开这个页面，下载会继续。").font(.caption).foregroundStyle(p.text3)
                }
                if !store.message.isEmpty { Text(store.message).font(.caption).textSelection(.enabled) }
                if !store.residues.isEmpty && !store.isRunning { residues }
            }
        }
        .onAppear {
            if store.plan == nil { store.loadBundled() }
            store.refresh(root: root)
        }
        .onChange(of: root) {
            store.cancelRequest()
            store.refresh(root: root)
        }
    }

    private var actions: some View {
        HStack {
            Button("选择下载清单…") {
                let panel = NSOpenPanel()
                panel.allowedContentTypes = [.json]
                guard panel.runModal() == .OK, let url = panel.url else { return }
                store.load(url)
            }
            .disabled(store.isRunning)
            if let plan = store.plan {
                Text("\(plan.revision.prefix(10)) · \(ReleaseDownloadStore.size(plan.total))"
                     + (store.installed ? " · 已安装" : "")).font(.caption)
                Spacer()
                if store.isRunning {
                    Button("暂停") { store.pause() }
                } else {
                    Button("下载或继续…") {
                        Task { await store.prepare(root: root, hasChosenRoot: hasChosenRoot, choose: chooseFolder) }
                    }
                }
            }
        }
    }

    private func confirmation(_ request: ReleaseDownloadStore.Request) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(request.text).font(.system(size: 12.5)).fixedSize(horizontal: false, vertical: true)
            if request.warnsStartupDisk {
                Text("这会占用系统所在磁盘的空间。想放到外置盘，请先到“存放位置”更改模型目录。")
                    .font(.system(size: 12)).foregroundStyle(p.text2)
            }
            HStack {
                Spacer()
                Button("取消") { store.cancelRequest() }.buttonStyle(GhostButtonStyle(height: 28))
                Button("确认下载") {
                    if let url = store.confirm() { choseRoot(url) }
                }
                .buttonStyle(PrimaryButtonStyle(height: 28))
            }
        }
        .padding(10)
        .background(RoundedRectangle(cornerRadius: 8).fill(p.amber.opacity(0.1)))
    }

    private var residues: some View {
        HStack {
            Text("未完成的下载占用 \(ReleaseDownloadStore.size(store.residueBytes))"
                 + (store.isBlocked ? "，其中有其他工具没下完的文件，清理后这个模型才能使用" : ""))
                .font(.caption).fixedSize(horizontal: false, vertical: true)
            Spacer()
            if confirmingClean {
                Text("清理后要从头下载，其他工具暂停的下载也不能再续传").font(.caption).foregroundStyle(p.text2)
                Button("取消") { confirmingClean = false }
                Button("确认清理") {
                    confirmingClean = false
                    Task { await store.cleanResidues(root: root) }
                }
            } else {
                Button("清理…") { confirmingClean = true }
            }
        }
    }

    private func chooseFolder() -> URL? {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.canCreateDirectories = true
        panel.message = "选择存放模型的目录，可以是外置盘或已有的 Hugging Face 缓存"
        panel.prompt = "放在这里"
        return panel.runModal() == .OK ? panel.url : nil
    }
}
