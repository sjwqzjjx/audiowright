// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 声音库的“内置”一栏：浏览、筛选、试听、下载。没下载也能看目录。
struct BuiltinVoicePane: View {
    let studio: VoiceStudio
    @State private var filter = BuiltinVoiceFilter()
    @State private var removing: [BuiltinVoice] = []
    @State private var confirmsAll = false
    @State private var showsAddress = false
    private var store: BuiltinVoiceStore { studio.builtin }
    private var voices: [BuiltinVoice] { store.library.voices }

    var body: some View {
        let shown = filter.apply(voices, installed: store.installed)
        VStack(alignment: .leading, spacing: 14) {
            header
            if !studio.missingBuiltin.isEmpty { needed }
            progress
            filters(shown.count)
            if shown.isEmpty {
                ContentUnavailableView("没有符合条件的声音", systemImage: "waveform.badge.magnifyingglass",
                                       description: Text("换个条件，或清除筛选。"))
                    .frame(maxWidth: .infinity)
            } else {
                LazyVStack(spacing: 0) {
                    ForEach(shown) { voice in
                        BuiltinVoiceRow(studio: studio, voice: voice) { removing = [voice] }
                        Divider()
                    }
                }
            }
            Text("内置声音由 AI 生成，不对应任何真人，以 CC0 许可公开，可以自由用于作品，包括商用。方言在试听里最明显，配音时本机模型主要带出口音和音色。")
                .font(.callout).foregroundStyle(.secondary)
        }
        .alert("删除已下载的声音？", isPresented: Binding(get: { !removing.isEmpty }, set: { if !$0 { removing = [] } }),
               presenting: removing) { items in
            Button("删除", role: .destructive) { remove(items) }
            Button("取消", role: .cancel) {}
        } message: { items in
            Text((items.count == 1 ? "将删除「\(items[0].name)」的本机文件。" : "将删除 \(items.count) 个内置声音的本机文件。")
                 + "以后可以重新下载，编号不变。用到它们的项目，已合成的句子保留，没合成的要等重新下载后才能合成。")
        }
        .alert("下载全部内置声音？", isPresented: $confirmsAll) {
            Button("下载") { store.download(voices) }
            Button("取消", role: .cancel) {}
        } message: {
            let left = store.pending(voices)
            Text("还有 \(left.count) 个没有下载，共 \(Self.size(left.reduce(0) { $0 + $1.bytes }))，装好后占用约 \(Self.size(left.reduce(0) { $0 + $1.installedBytes }))。")
        }
    }

    private var header: some View {
        HStack {
            let starters = store.pending(store.starters)
            Text("内置声音 · 共 \(voices.count) 个，已下载 \(store.installed.count) 个").font(.headline)
            Spacer()
            if !starters.isEmpty {
                Button("下载推荐的 \(starters.count) 个（\(Self.size(starters.reduce(0) { $0 + $1.bytes }))）") {
                    store.download(store.starters)
                }
                .buttonStyle(.borderedProminent)
                .help("普通话男女老少各几个，够给一本书配音")
            }
            Menu("更多") {
                Button("下载全部…") { confirmsAll = true }.disabled(store.pending(voices).isEmpty)
                Button("从文件夹安装…") { chooseFolder() }
                Button("设置下载地址…") { showsAddress = true }
                Divider()
                Button("删除全部已下载的…", role: .destructive) { removing = voices.filter(store.isInstalled) }
                    .disabled(store.installed.isEmpty || store.isRunning)
            }
            .fixedSize()
            .popover(isPresented: $showsAddress, arrowEdge: .bottom) { address }
        }
    }

    private var needed: some View {
        let missing = studio.missingBuiltin
        return HStack {
            Label("本书用到 \(missing.count) 个还没下载的内置声音：\(missing.prefix(6).map(\.name).joined(separator: "、"))\(missing.count > 6 ? "等" : "")",
                  systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
            Button("下载") { store.download(missing) }
        }
    }

    @ViewBuilder private var progress: some View {
        if store.isRunning {
            HStack {
                ProgressView(value: Double(min(store.done, store.total)), total: Double(max(1, store.total)))
                Text("\(store.done) / \(store.total)").monospacedDigit()
                Button("停止") { store.cancel() }
            }
        } else if let message = store.message {
            HStack {
                Text(message).foregroundStyle(.secondary)
                if !store.failed.isEmpty { Button("重试") { store.download(store.failed) } }
            }
        }
    }

    private func filters(_ count: Int) -> some View {
        HStack(spacing: 8) {
            HeaderSearchField(prompt: "搜索名字或特色", text: $filter.text, width: 190, shortcut: "f")
            picker("语言 / 方言", $filter.dialect) { [$0.dialect] }
            picker("性别", $filter.gender) { [$0.gender] }
            Picker("年龄", selection: $filter.age) {
                Text("年龄").tag("")
                ForEach(["儿童", "少年", "青年", "中年", "老年"], id: \.self) { Text($0).tag($0) }
            }.labelsHidden().fixedSize()
            picker("适合", $filter.use) { $0.uses }
            Toggle("只看已下载", isOn: $filter.installedOnly)
            if filter.isActive {
                Text("\(count) 个").foregroundStyle(.secondary)
                Button("清除") { filter = BuiltinVoiceFilter() }.buttonStyle(.link)
            }
        }
    }

    private func picker(_ title: String, _ value: Binding<String>, _ key: @escaping (BuiltinVoice) -> [String]) -> some View {
        Picker(title, selection: value) {
            Text(title).tag("")
            ForEach(BuiltinVoiceFilter.options(voices, key), id: \.self) { Text($0).tag($0) }
        }.labelsHidden().fixedSize()
    }

    private var address: some View {
        @Bindable var store = store
        return VStack(alignment: .leading, spacing: 8) {
            Text("下载地址").font(.headline)
            TextField(store.library.release, text: $store.mirror).textFieldStyle(.roundedBorder).frame(width: 420)
            Text("留空时从 GitHub 下载。下载慢可以填镜像地址，每个文件都会核对校验值，内容不一致不会安装。")
                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        }.padding(14).frame(width: 450)
    }

    private func chooseFolder() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.message = "选择放有内置声音 WAV 文件的文件夹"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        store.install(from: url)
    }

    private func remove(_ items: [BuiltinVoice]) {
        studio.run("正在删除…", cancellable: false) {
            let result: Result<Void, any Error>
            do { result = .success(try await store.remove(items)) } catch { result = .failure(error) }
            // 停下仍在用这些声音的合成，释放已缓存的参考音。
            if let renderer = studio.model.renderer { _ = await renderer.restart() }
            _ = try? await studio.model.client?.unloadIdleWorkers()
            try await studio.refresh()
            try result.get()
        }
    }

    static func size(_ bytes: Int64) -> String { ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file) }
}

private struct BuiltinVoiceRow: View {
    @Environment(\.palette) private var p
    let studio: VoiceStudio
    let voice: BuiltinVoice
    let onRemove: () -> Void
    private var store: BuiltinVoiceStore { studio.builtin }

    var body: some View {
        let key = VoiceStudio.referenceKey(voice.voiceID)
        let playing = studio.preview.playingID == key
        HStack(spacing: 12) {
            AuditionButton(isPlaying: playing, size: 30,
                           help: store.isInstalled(voice) ? "试听" : "下载并试听（\(BuiltinVoicePane.size(voice.bytes))）") {
                studio.listen(voice)
            }
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 8) {
                    Text(voice.name).bold()
                    Text("\(voice.dialect) · \(voice.person)").foregroundStyle(.secondary)
                    ForEach(voice.uses, id: \.self) { use in
                        Text(use).font(.caption).padding(.horizontal, 6).padding(.vertical, 1)
                            .background(Capsule().fill(p.field)).overlay(Capsule().strokeBorder(p.line))
                    }
                    if studio.referenced.contains(voice.voiceID) { Text("本书正在使用").font(.caption).foregroundStyle(.secondary) }
                }
                Text(voice.trait).font(.callout).foregroundStyle(.secondary).lineLimit(1).help(voice.trait)
            }
            Spacer()
            trailing
        }
        .padding(.vertical, 8)
        .accessibilityElement(children: .contain)
    }

    @ViewBuilder private var trailing: some View {
        if store.isInstalled(voice) {
            Menu("已下载") {
                Button("用配音模型试读") { studio.preview.toggle(voiceID: voice.voiceID, language: voice.language) }
                Button("删除…", role: .destructive, action: onRemove)
            }.fixedSize()
        } else {
            switch store.phases[voice.id] {
            case .waiting: Text("等待中").foregroundStyle(.secondary)
            case .loading: ProgressView().controlSize(.small)
            case .failed(let reason):
                Text(reason).font(.callout).foregroundStyle(.orange)
                Button("重试") { store.download([voice]) }
            case nil: Button("下载") { store.download([voice]) }
            }
        }
    }
}
