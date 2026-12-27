// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 素材库的“内置”一栏：浏览、筛选、试听、下载。没下载也能看目录。
struct BuiltinSoundList: View {
    /// 用到书里的按钮文字；没有打开的书时为 nil。
    let useTitle: String?
    let playing: String?
    let busy: Bool
    let listen: (BuiltinSound) -> Void
    let use: (BuiltinSound) -> Void
    @State private var query = ""
    @State private var kind = ""
    @State private var group = ""
    @State private var confirmsShown = false
    @State private var showsAddress = false
    @State private var failure: String?
    private let store = BuiltinSoundStore.shared

    var body: some View {
        let shown = store.library.filter(kind: kind, group: group, text: query)
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                TextField("查找名称、标签或场景，例如 雨、脚步、紧张", text: $query)
                Picker("场景", selection: $group) {
                    Text("全部场景").tag("")
                    ForEach(store.library.groups(kind: kind), id: \.self) { Text($0).tag($0) }
                }.labelsHidden().fixedSize()
            }
            Picker("类别", selection: $kind) {
                Text("全部").tag("")
                Text("配乐").tag("music")
                Text("环境").tag("ambience")
                Text("音效").tag("sfx")
            }.pickerStyle(.segmented).labelsHidden()
                .onChange(of: kind) { _, _ in group = "" }
            status(shown)
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 8) {
                    if shown.isEmpty { Text("没有匹配的素材，换个词试试。").foregroundStyle(.secondary) }
                    ForEach(shown) { sound in
                        row(sound)
                        Divider()
                    }
                }
            }
            Text("内置素材由 AI 生成，以 CC0 许可公开，可以自由用于作品，包括商用。")
                .font(.caption).foregroundStyle(.secondary)
        }
        .task { await store.refresh() }
        .alert("下载列出的素材？", isPresented: $confirmsShown) {
            Button("下载") { store.download(shown) }
            Button("取消", role: .cancel) {}
        } message: {
            let left = store.pending(shown)
            Text("共 \(left.count) 个，下载 \(Self.size(left.reduce(0) { $0 + $1.bytes }))，装好后占用约 \(Self.size(left.reduce(0) { $0 + $1.installedBytes }))。平时不用先下载，试听或使用时会自动下载那一个。")
        }
    }

    private func status(_ shown: [BuiltinSound]) -> some View {
        HStack {
            if store.isRunning {
                ProgressView(value: Double(min(store.done, store.total)), total: Double(max(1, store.total)))
                Text("\(store.done) / \(store.total)").monospacedDigit()
                Button("停止") { store.cancel() }
            } else {
                Text(failure ?? store.message ?? "列出 \(shown.count) 个，共 \(store.library.sounds.count) 个，已下载 \(store.installed.count) 个")
                    .font(.caption).foregroundStyle(failure == nil ? Color.secondary : .red).lineLimit(2)
                if !store.failed.isEmpty { Button("重试") { store.download(store.failed) } }
                Spacer()
            }
            Menu("更多") {
                Button("下载列出的 \(store.pending(shown).count) 个…") { confirmsShown = true }
                    .disabled(store.pending(shown).isEmpty)
                Button("设置下载地址…") { showsAddress = true }
            }
            .fixedSize()
            .popover(isPresented: $showsAddress, arrowEdge: .bottom) { address }
        }
    }

    private func row(_ sound: BuiltinSound) -> some View {
        HStack(spacing: 8) {
            let isPlaying = playing == sound.assetID
            Button(isPlaying ? "停止" : "试听", systemImage: isPlaying ? "stop.fill" : "play.fill") { listen(sound) }
                .labelStyle(.iconOnly)
                .help(store.isInstalled(sound) ? "试听" : "下载并试听（\(Self.size(sound.bytes))）")
            VStack(alignment: .leading, spacing: 2) {
                Text(sound.name).fontWeight(.medium)
                Text("\(sound.asset.typeName) · \(sound.group) · \(sound.duration, specifier: "%.1f") 秒")
                    .font(.caption).foregroundStyle(.secondary)
                if case .failed(let reason) = store.phases[sound.id] {
                    Text(reason).font(.caption).foregroundStyle(.orange)
                }
            }
            Spacer()
            state(sound)
            if let useTitle { Button(useTitle) { use(sound) }.lineLimit(1).disabled(busy) }
        }
    }

    @ViewBuilder private func state(_ sound: BuiltinSound) -> some View {
        switch store.phases[sound.id] {
        case .waiting: Text("排队中").font(.caption).foregroundStyle(.secondary)
        case .loading: ProgressView().controlSize(.small)
        default:
            if store.isInstalled(sound), !store.canRemove(sound) {
                Image(systemName: "checkmark.circle").foregroundStyle(.secondary)
                    .accessibilityLabel("已有").help("你导入过同样的音频，可以在“我的素材”里管理")
            } else if store.isInstalled(sound) {
                Menu {
                    Button("删除本机文件", role: .destructive) { remove(sound) }
                } label: { Image(systemName: "checkmark.circle").accessibilityLabel("已下载") }
                    .menuStyle(.borderlessButton).fixedSize().help("已下载。已加入书里的那份不受删除影响")
            } else {
                Button("下载", systemImage: "arrow.down.circle") { store.download([sound]) }
                    .labelStyle(.iconOnly).buttonStyle(.borderless).help("下载（\(Self.size(sound.bytes))）")
            }
        }
    }

    private var address: some View {
        @Bindable var store = store
        return VStack(alignment: .leading, spacing: 8) {
            Text("下载地址").font(.headline)
            TextField("留空时从 GitHub 下载", text: $store.mirror).textFieldStyle(.roundedBorder).frame(width: 420)
            Text("下载慢可以填镜像地址，里面要直接放着全部 FLAC 文件。每个文件都会核对校验值，内容不一致不会安装。")
                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        }.padding(14).frame(width: 450)
    }

    private func remove(_ sound: BuiltinSound) {
        Task {
            do { try await store.remove(sound); failure = nil } catch { failure = error.localizedDescription }
        }
    }

    static func size(_ bytes: Int64) -> String { ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file) }
}
