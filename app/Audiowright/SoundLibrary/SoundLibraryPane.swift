// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AVFoundation
import SwiftUI
import UniformTypeIdentifiers

/// 素材、起始句、增益偏移（dB）。写入成功返回音轨 id，失败返回 nil。
typealias SoundInsert = (SoundAsset, Int64?, Double?) async -> Int64?

struct SoundLibraryPage: View {
    @Environment(AppModel.self) private var model
    @State private var generation: Kind?
    private enum Kind: String, Identifiable {
        case music, effect
        var id: String { rawValue }
    }

    var body: some View {
        VStack(spacing: 0) {
            PageHeader(title: "素材库") {
                PrimaryMenu(title: "生成", systemImage: "waveform.badge.plus") {
                    Button("生成音效…") { generation = .effect }
                    Button("生成配乐…") { generation = .music }
                }
            }
            ProjectSounds(model: model, store: nil, anchor: nil, onInsert: nil, onGenerate: nil)
                .disabled(model.movingSounds)
                .padding(.horizontal, 18).padding(.bottom, 14)
        }
        .sheet(item: $generation) { kind in
            let music = kind == .music
            GenerationPane(model: model, prompt: "", music: music) { file, version, params in
                generation = nil
                Task {
                    await model.waitForSoundMove()
                    do {
                        _ = try await SoundLibrary.shared.archive(file, root: SoundLibrary.sharedRoot,
                                                                  music: music, version: version, params: params)
                    } catch { model.banner = CoreErrorText.message(error) }
                }
            }
        }
    }
}

struct SoundLibraryPane: View {
    let model: AppModel
    let anchor: Int64?
    let onInsert: SoundInsert
    let onGenerate: (String, Bool, Int64) -> Void
    let onBusy: (Bool) -> Void

    /// `onBusy`：正在取用素材。这期间插入位置和替换目标不能再改。
    init(model: AppModel, anchor: Int64? = nil, onBusy: @escaping (Bool) -> Void = { _ in }, onInsert: @escaping SoundInsert,
         onGenerate: @escaping (String, Bool, Int64) -> Void) {
        self.model = model
        self.anchor = anchor
        self.onInsert = onInsert
        self.onGenerate = onGenerate
        self.onBusy = onBusy
    }

    var body: some View {
        if let store = model.project {
            ProjectSounds(model: model, store: store, anchor: anchor ?? store.selectedSegmentID, onInsert: onInsert, onGenerate: onGenerate, onBusy: onBusy)
                .id(ObjectIdentifier(store))
        } else {
            ContentUnavailableView("请先打开项目", systemImage: "music.note.list")
        }
    }
}

private struct ProjectSounds: View {
    let model: AppModel
    let store: ProjectStore?
    let anchor: Int64?
    let onInsert: SoundInsert?
    let onGenerate: ((String, Bool, Int64) -> Void)?
    var onBusy: (Bool) -> Void = { _ in }
    private var root: URL { store?.url ?? SoundLibrary.sharedRoot }
    @State private var assets: [SoundAsset] = []
    @State private var query = ""
    @State private var kind = ""
    @State private var loop = false
    @State private var tab = Tab.own
    private enum Tab { case own, builtin, suggestions }
    @State private var importing: URL?
    @State private var editing: SoundAsset?
    @State private var removing: SoundUsage?
    @State private var inserting = false
    @State private var missing: [SoundReference] = []
    @State private var matching: SoundReference?
    @State private var errorMessage: String?
    @State private var loading = false
    @State private var player: AVAudioPlayer?
    @State private var playing: String?
    @State private var previewURL: URL?
    @State private var playback: Task<Void, Never>?
    @State private var version = 0
    @State private var visible = false

    private var filtered: [SoundAsset] {
        assets.filter {
            // 公共素材库里下载的内置素材归在“内置素材”一栏。
            (store != nil || !BuiltinSound.isBuiltin($0.id)) && (kind.isEmpty || $0.kind == kind) && $0.matches(query)
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Picker("素材与建议", selection: $tab) {
                Text(store == nil ? "我的素材" : "项目素材").tag(Tab.own)
                Text("内置素材").tag(Tab.builtin)
                if store != nil { Text("音效建议").tag(Tab.suggestions) }
            }.pickerStyle(.segmented).labelsHidden()
            HStack {
                Button("导入…", systemImage: "square.and.arrow.down") {
                    matching = nil
                    importing = pick()
                }
                Button("刷新", systemImage: "arrow.clockwise") { version += 1 }
                    .labelStyle(.iconOnly).disabled(loading)
                Spacer()
                if playing != nil {
                    Button("停止", systemImage: "stop.fill", action: stop).labelStyle(.iconOnly)
                }
                Toggle("循环试听", isOn: $loop).toggleStyle(.checkbox)
                    .onChange(of: loop) { _, value in player?.numberOfLoops = value ? -1 : 0 }
            }
            if loading { ProgressView().controlSize(.small) }
            if let errorMessage {
                Text(errorMessage).foregroundStyle(.red).font(.callout).textSelection(.enabled)
            }
            if tab == .suggestions, let store, let onInsert, let onGenerate {
                SoundSuggestionsPane(store: store, anchor: anchor, assets: assets, playing: playing, listen: { choice in
                    switch choice {
                    case .local(let asset): listen(asset)
                    case .builtin(let sound): listen(sound)
                    }
                }, onInsert: onInsert, onGenerate: onGenerate)
                    .id(store.selectedChapterID)
            } else if tab == .builtin {
                BuiltinSoundList(useTitle: store != nil ? "使用素材" : model.project.map { "加入《\($0.summary.title)》" },
                                 playing: playing, busy: inserting, listen: listen, use: use)
            } else {
                TextField("查找名称或标签", text: $query)
                Picker("类别", selection: $kind) {
                    Text("全部").tag("")
                    Text("配乐").tag("music")
                    Text("环境").tag("ambience")
                    Text("音效").tag("sfx")
                }.pickerStyle(.segmented).labelsHidden()
                Text(store == nil ? "WAV、MP3、M4A · 所有书籍共用" : "WAV、MP3、M4A · 随项目保存")
                    .font(.caption).foregroundStyle(.secondary)
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 10) {
                        ForEach(missing, id: \.self) { ref in
                            HStack {
                                Text("项目缺少\(SoundAsset.kinds[ref.kind] ?? "素材") · \(ref.fingerprint.prefix(12))")
                                    .foregroundStyle(.orange)
                                Spacer()
                                if let sound = BuiltinSounds.shared[ref] {
                                    Button("重新下载") { repair(sound) }.disabled(inserting)
                                }
                                Button("重连…") {
                                    matching = ref
                                    importing = pick(raw: true)
                                }
                            }
                        }
                        if filtered.isEmpty && !loading { Text("没有匹配的素材").foregroundStyle(.secondary) }
                        ForEach(filtered) { asset in
                            row(asset)
                            Divider()
                        }
                    }
                }
            }
        }
        .onAppear { visible = true }
        .onDisappear { visible = false; stop(); onBusy(false) }
        .onChange(of: inserting) { _, value in onBusy(value) }
        .onReceive(NotificationCenter.default.publisher(for: SoundLibrary.changed)) { notification in
            if notification.object as? URL == root { version += 1 }
        }
        .task(id: version) {
            loading = true
            defer { if !Task.isCancelled { loading = false } }
            do {
                let list = try await SoundLibrary.shared.refresh(projectURL: root)
                guard !Task.isCancelled else { return }
                assets = list
                errorMessage = nil
                missing = []
                guard let store else { return }
                let project = store.project
                let refs = try await Task.detached { try VoiceProjectShare.soundReferences(in: project) }.value
                guard !Task.isCancelled else { return }
                missing = Set(refs).subtracting(list.map(SoundReference.init)).sorted { $0.fingerprint < $1.fingerprint }
            } catch {
                if !Task.isCancelled { errorMessage = error.localizedDescription }
            }
        }
        .dropDestination(for: URL.self) { urls, _ in
            guard urls.count == 1, let first = urls.first, first.isFileURL else { return false }
            matching = nil
            importing = first
            return true
        }
        .sheet(isPresented: Binding(get: { importing != nil }, set: { if !$0 { importing = nil } })) {
            if let importing { SoundImportSheet(file: importing, root: root, matching: matching) }
        }
        .sheet(item: $editing) { SoundEditSheet(asset: $0, root: root) }
        .alert("删除「\(removing?.asset.name ?? "")」？", isPresented: Binding(
            get: { removing != nil }, set: { if !$0 { removing = nil } }), presenting: removing) { usage in
            Button("删除", role: .destructive) { remove(usage.asset) }
            Button("取消", role: .cancel) {}
        } message: { Text($0.message) }
    }

    private func row(_ asset: SoundAsset) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            HStack {
                Text(asset.name).fontWeight(.medium)
                Spacer()
                Text("\(asset.typeName) · \(asset.duration, specifier: "%.1f") 秒")
                    .font(.caption).foregroundStyle(.secondary)
            }
            if !asset.tags.isEmpty {
                Text(asset.tags.joined(separator: " · ")).font(.caption).foregroundStyle(.secondary)
            }
            DisclosureGroup("来源与许可") {
                VStack(alignment: .leading) {
                    Text("\(asset.credit ?? asset.source) · \(Int(asset.originalRate)) Hz · \(asset.originalChannels) 声道")
                    Text("\(asset.license) · \(asset.shareable ? "允许随项目分享" : "仅本项目")")
                    if let generation = asset.generation {
                        Text("\(generation.modelVersion) · \(generation.prompt)")
                        if let seed = generation.seed { Text("种子 \(String(seed))") }
                        ForEach(generation.parameters.keys.sorted(), id: \.self) { key in
                            Text("\(key)  \(generation.parameters[key] ?? "")")
                        }
                    }
                    Text(asset.fingerprint).monospaced().textSelection(.enabled)
                }.frame(maxWidth: .infinity, alignment: .leading)
            }.font(.caption)
            if let note = asset.originalProblem {
                Text(note).font(.caption).foregroundStyle(.secondary)
            }
            if let problem = asset.problem {
                Text(problem).foregroundStyle(.orange)
                if asset.originalHash != nil || SoundPreset.allCases.contains(where: { $0.id == asset.id }) {
                    Button("从项目原件或内置库修复") {
                        Task {
                            do { _ = try await SoundLibrary.shared.restore(asset, projectURL: root) }
                            catch { errorMessage = error.localizedDescription }
                        }
                    }
                }
                HStack {
                    if let sound = BuiltinSounds.shared[SoundReference(asset)] {
                        Button("重新下载") { repair(sound) }.disabled(inserting)
                    }
                    Button("重连音频…") {
                        guard let file = pick(raw: true) else { return }
                        Task {
                            do { _ = try await SoundLibrary.shared.relink(asset, projectURL: root, fileURL: file) }
                            catch { errorMessage = error.localizedDescription }
                        }
                    }
                    Spacer()
                    manage(asset)
                }
            } else {
                HStack {
                    Button(playing == asset.id ? "停止" : "试听",
                           systemImage: playing == asset.id ? "stop.fill" : "play.fill") { listen(asset) }
                    Spacer()
                    manage(asset)
                    if store != nil {
                        Button("使用素材") { use(asset) }.disabled(inserting)
                    } else if let project = model.project {
                        Button("加入《\(project.summary.title)》") {
                            inserting = true
                            Task {
                                defer { inserting = false }
                                do {
                                    _ = try await SoundLibrary.shared.copyAsset(asset, from: root, to: project.url)
                                    model.banner = "已加入《\(project.summary.title)》的混音素材"
                                } catch { errorMessage = error.localizedDescription }
                            }
                        }.lineLimit(1).disabled(inserting)
                    }
                }
            }
        }
    }

    @ViewBuilder private func manage(_ asset: SoundAsset) -> some View {
        if !SoundPreset.isBuiltin(asset.id) {
            if !BuiltinSound.isBuiltin(asset.id) { Button("编辑…") { editing = asset } }
            Button("删除…") { confirmRemoval(asset) }
        }
    }

    private func use(_ asset: SoundAsset) {
        inserting = true
        Task {
            defer { inserting = false }
            do {
                let current = try await SoundLibrary.shared.verified(asset, projectURL: root)
                guard visible else { return }
                stop()
                _ = await onInsert?(current, nil, nil)
            } catch { errorMessage = error.localizedDescription }
        }
    }

    /// 内置素材：先下载并复制到书里，再插入或提示已加入。
    private func use(_ sound: BuiltinSound) {
        guard let project = store ?? model.project else { return }
        inserting = true
        Task {
            defer { inserting = false }
            do {
                let asset = try await BuiltinSoundStore.shared.obtain(sound, for: project.url)
                errorMessage = nil
                guard visible else { return }
                if let onInsert {
                    stop()
                    _ = await onInsert(asset, nil, nil)
                } else {
                    model.banner = "已加入《\(project.summary.title)》的混音素材"
                }
            } catch { errorMessage = error.localizedDescription }
        }
    }

    private func repair(_ sound: BuiltinSound) {
        inserting = true
        Task {
            defer { inserting = false }
            do {
                _ = try await BuiltinSoundStore.shared.obtain(sound, for: root)
                errorMessage = nil
                version += 1
            } catch { errorMessage = error.localizedDescription }
        }
    }

    private func confirmRemoval(_ asset: SoundAsset) {
        guard let store else {
            removing = SoundUsage(asset: asset, tracks: 0, chapters: [])
            return
        }
        let project = store.project, library = assets
        Task {
            do { removing = try await Task.detached { try SoundUsage.read(asset, library: library, project: project) }.value }
            catch { errorMessage = CoreErrorText.message(error) }
        }
    }

    private func remove(_ asset: SoundAsset) {
        if playing == asset.id { stop() }
        Task {
            do { try await SoundLibrary.shared.remove(asset, projectURL: root) }
            catch { errorMessage = error.localizedDescription }
        }
    }

    private func pick(raw: Bool = false) -> URL? {
        let panel = NSOpenPanel()
        panel.allowedContentTypes = raw ? [.audio, UTType(filenameExtension: "f32") ?? .data] : [.audio]
        return panel.runModal() == .OK ? panel.url : nil
    }

    private func stop() {
        playback?.cancel()
        playback = nil
        player?.stop()
        player = nil
        playing = nil
        if let previewURL { try? FileManager.default.removeItem(at: previewURL) }
        previewURL = nil
    }

    private func listen(_ asset: SoundAsset) {
        let root = self.root
        listen(asset.id) { (asset, root) }
    }

    /// 没下载的先下载，从公共素材库播放。
    private func listen(_ sound: BuiltinSound) {
        listen(sound.assetID) { (try await BuiltinSoundStore.shared.obtain(sound), BuiltinSoundStore.shared.root) }
    }

    private func listen(_ id: String, source: @escaping @MainActor () async throws -> (SoundAsset, URL)) {
        let same = playing == id
        stop()
        guard !same else { return }
        // 两路声音不叠在一起：先停下正在播的章节和其他试听。
        model.pausePlaybackForAudition()
        playing = id
        playback = Task {
            do {
                let (asset, root) = try await source()
                guard !Task.isCancelled else { return }
                // 下载期间用户可能又放起了别的声音。
                model.pausePlaybackForAudition()
                let worker = Task.detached { try SoundAudio.preview(asset, project: root) }
                let url = try await withTaskCancellationHandler { try await worker.value } onCancel: { worker.cancel() }
                guard !Task.isCancelled else { try? FileManager.default.removeItem(at: url); return }
                previewURL = url
                let audio = try AVAudioPlayer(contentsOf: url)
                audio.numberOfLoops = loop ? -1 : 0
                player = audio
                guard audio.play() else { throw SoundError.playback }
                while audio.isPlaying { try await Task.sleep(for: .milliseconds(150)) }
                if !Task.isCancelled { stop() }
            } catch {
                if !Task.isCancelled { stop(); errorMessage = error.localizedDescription }
            }
        }
    }
}

private struct SoundImportSheet: View {
    let file: URL
    let root: URL
    let matching: SoundReference?
    @Environment(\.dismiss) private var dismiss
    @State private var details = SoundDetails()
    @State private var kind = "sfx"
    @State private var working = false
    @State private var failure: String?

    var body: some View {
        Form {
            Text(matching == nil ? "导入项目素材" : "重连项目素材").font(.headline)
            if let matching { Text(matching.fingerprint).font(.caption.monospaced()).textSelection(.enabled) }
            Text(file.lastPathComponent).lineLimit(1).truncationMode(.middle)
            Picker("类别", selection: $kind) {
                Text("音效").tag("sfx")
                Text("环境声").tag("ambience")
                Text("配乐").tag("music")
            }.disabled(matching != nil)
            SoundDetailFields(details: $details)
            if let failure { Text(failure).foregroundStyle(.red) }
            HStack {
                Button("取消") { dismiss() }.keyboardShortcut(.cancelAction)
                Button(working ? "导入中…" : "保存到项目") {
                    working = true
                    Task {
                        do {
                            _ = try await SoundLibrary.shared.importFile(
                                projectURL: root, fileURL: file, name: details.name, kind: kind,
                                tags: details.tagList, license: details.license, credit: details.credit,
                                shareable: details.shareable, matching: matching)
                            dismiss()
                        } catch { failure = error.localizedDescription; working = false }
                    }
                }.keyboardShortcut(.defaultAction).disabled(!details.isComplete)
            }
        }
        .disabled(working).interactiveDismissDisabled(working)
        .padding(20).frame(width: 400)
        .onAppear {
            details.name = file.deletingPathExtension().lastPathComponent
            if let matching { kind = matching.kind }
        }
    }
}
