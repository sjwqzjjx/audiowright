// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import AWInference
import AWInferenceProtocol
import SwiftUI
import UniformTypeIdentifiers

@MainActor @Observable
final class VoiceStudio {
    enum Page: String, CaseIterable {
        case library = "声音库", clone = "录音克隆", design = "声音设计", cast = "全书试配", versions = "模型与成品"
        var icon: String {
            switch self {
            case .library: "waveform.circle"
            case .clone: "mic"
            case .design: "wand.and.stars"
            case .cast: "person.3"
            case .versions: "clock.arrow.circlepath"
            }
        }
    }
    /// 声音库分成用户自己的和随 App 提供的。
    enum Section: String, CaseIterable { case mine = "我的", builtin = "内置" }

    let model: AppModel
    let builtin: BuiltinVoiceStore
    var page = Page.library
    var section = Section.mine
    var draft = VoiceDraft()
    let recorder = VoiceRecorder()
    var records: [VoiceRecord] = []
    var selected: String?
    var referenced: [String] = []
    var message: String?
    var progress: String?
    var cancellable = true
    /// 离开页面后仍要做完的操作（处理刚录好的声音，取消就丢了）。
    @ObservationIgnored private var keepsRunning = false
    var health = VoiceVaultHealth()
    @ObservationIgnored private var work: Task<Void, Never>?
    /// 当前这次操作。停止后旧操作即使迟迟不返回，也不能再改界面状态或释放新操作的暂停。
    @ObservationIgnored private var token = UUID()
    @ObservationIgnored private var endHold: (() -> Void)?

    /// 等下载完再播放的内置声音。
    @ObservationIgnored private var awaited: String?

    init(_ model: AppModel, builtin: BuiltinVoiceStore? = nil) {
        self.model = model
        self.builtin = builtin ?? BuiltinVoiceStore()
        self.builtin.onFinished = { [weak self] in try? await self?.refresh() }
        self.builtin.onSettled = { [weak self] voice, ready in self?.playIfAwaited(voice, ready) }
    }
    var client: InferenceClient {
        get throws {
            guard let client = model.client else { throw StudioFailure("请连接本机推理服务。") }
            return client
        }
    }
    var root: URL { URL(fileURLWithPath: model.settings.serviceConfig.modelsRoot, isDirectory: true) }
    var preview: VoicePreview { model.voicePreview }
    var busy: Bool { progress != nil }
    /// 用户自己的声音。
    var mine: [VoiceRecord] { records.filter { !builtin.library.contains($0.id) } }
    var active: VoiceRecord? { mine.first { $0.id == selected } }
    var missing: [String] {
        referenced.filter { id in
            id.hasPrefix("clone:") && !builtin.library.contains(id) && !records.contains { $0.id == id && $0.isUsable }
        }
    }
    /// 当前项目用到、本机还没下载的内置声音。
    var missingBuiltin: [BuiltinVoice] { builtin.pending(referenced.compactMap { builtin.library[$0] }) }

    func refresh() async throws {
        let project = model.project?.project
        let result = try await Task.detached {
            (try VoiceVault.shared.list(), try project?.referencedVoiceIds() ?? [], try VoiceVault.shared.health())
        }.value
        try Task.checkCancellation()
        records = result.0.sorted { $0.createdAt > $1.createdAt }
        referenced = result.1
        health = result.2
        builtin.sync(records)
        if active == nil { selected = mine.first?.id }
        VoiceCatalog.update(records)
        model.voiceLibraryVersion += 1
    }

    func run(_ title: String, hold: Bool = false, temporary: URL? = nil, cancellable: Bool = true,
             keepsRunning: Bool = false, _ op: @escaping @MainActor () async throws -> Void) {
        guard !busy else { return }
        preview.stop()
        preview.errorText = nil
        self.cancellable = cancellable
        self.keepsRunning = keepsRunning
        progress = title
        message = nil
        let token = UUID()
        self.token = token
        work = Task {
            defer {
                if let temporary { try? FileManager.default.removeItem(at: temporary) }
                finish(token)
            }
            do {
                if hold {
                    try await withMemory(token, op)
                } else {
                    try Task.checkCancellation()
                    try await op()
                }
            } catch {
                if !Task.isCancelled, self.token == token {
                    message = (error as? InferenceError)?.message ?? error.localizedDescription
                }
            }
        }
    }

    /// 录音处理和语音识别会另起进程：先停下渲染，再向推理服务占住内存预算。
    private func withMemory(_ token: UUID, _ op: @MainActor () async throws -> Void) async throws {
        if let reason = preview.blockedReason?() { throw StudioFailure(reason) }
        if let renderer = model.renderer {
            guard !renderer.isHeldForReadback else { throw StudioFailure("请先结束逐句回听。") }
            endHold = { renderer.endReadbackHold() }
            guard await renderer.beginReadbackHold() else { throw StudioFailure("还有句子在合成，稍后重试。") }
        }
        try Task.checkCancellation()
        guard let client = model.client else { return try await op() }
        let id = token.uuidString
        try await client.holdMemory(id: id, peakMB: MemoryBudget.voicePreparationPeakMB)
        // 操作返回时它启动的进程已经退出，这时才归还。
        defer { client.releaseMemory(id: id) }
        try Task.checkCancellation()
        try await op()
    }

    private func finish(_ token: UUID) {
        guard self.token == token else { return }
        progress = nil
        work = nil
        endHold?()
        endHold = nil
    }

    /// 立即把界面还给用户，不等仍卡在磁盘或服务里的操作返回。
    /// 正在写入声音库的操作不打断：窗口照样可以关，写入在后台做完。
    func stop() {
        preview.stop()
        recorder.discard()
        guard busy, cancellable else { return }
        work?.cancel()
        finish(token)
        token = UUID()
    }

    /// 离开声音库页面。草稿留着，回来接着做。
    func leave() {
        awaited = nil
        if busy, keepsRunning { preview.stop() } else { stop() }
    }

    func record(_ purpose: VoiceRecorder.Purpose) {
        if let current = recorder.purpose, let url = recorder.finish() {
            run("正在处理录音…", hold: true, temporary: url, keepsRunning: true) { [self] in
                if current == .statement { try await draft.verify(url, root: root) }
                else { try await draft.load(url, root: root, recorded: true) }
            }
        } else {
            model.player?.stop()
            run("准备录音…") { [self] in try await recorder.begin(purpose) }
        }
    }

    static func referenceKey(_ id: String) -> String { id + "-reference" }

    /// 播放参考音；内置声音没下载时先下载这一个。
    func listen(_ voice: BuiltinVoice) {
        awaited = nil
        if builtin.isInstalled(voice) { return playReference(voice.voiceID) }
        preview.stop()
        if builtin.downloadFirst(voice) { awaited = voice.voiceID }
    }

    private func playIfAwaited(_ voice: BuiltinVoice, _ ready: Bool) {
        guard awaited == voice.voiceID else { return }
        awaited = nil
        // 已经去做别的事就不出声，尤其不能录进话筒。
        guard ready, page == .library, section == .builtin, recorder.purpose == nil else { return }
        playReference(voice.voiceID)
    }

    func stopListening() {
        awaited = nil
        preview.stop()
    }

    func playReference(_ id: String) {
        Task {
            do {
                let ref = try await Task.detached { try VoiceVault.shared.reference(for: id) }.value
                preview.listen(ref.pcm, key: Self.referenceKey(id))
            } catch { message = error.localizedDescription }
        }
    }

    func pickFile(_ types: [UTType] = []) -> URL? {
        let panel = NSOpenPanel()
        panel.allowedContentTypes = types
        panel.allowsMultipleSelection = false
        return panel.runModal() == .OK ? panel.url : nil
    }

    func save() {
        run("正在写入声音库…", cancellable: false) { [self] in
            let saved = try await draft.save()
            selected = saved.id
            try await refresh()
            page = .library
            section = .mine
            draft = VoiceDraft()
            message = "已保存第 \(saved.revision) 版。现有项目保留原声音，可在全书试配中预览替换。"
        }
    }
}

struct VoiceStudioView: View {
    let studio: VoiceStudio

    var body: some View {
        @Bindable var state = studio
        VStack(spacing: 0) {
            PageHeader(title: "声音库") {
                if let title = studio.progress {
                    ProgressView().controlSize(.small)
                    Text(title)
                    if studio.cancellable { Button("取消") { studio.stop() } }
                } else if let purpose = studio.recorder.purpose {
                    Label(studio.recorder.status, systemImage: studio.recorder.reachedLimit ? "stop.circle" : "record.circle")
                        .foregroundStyle(.red)
                    Button(studio.recorder.reachedLimit ? "使用录音" : "结束录音") { studio.record(purpose) }
                    Button("放弃") { studio.recorder.discard() }
                } else if studio.preview.playingID != nil || studio.preview.loadingID != nil {
                    Button("停止试听") { studio.preview.stop() }
                }
            }
            Divider()
            HStack(spacing: 0) {
                List(VoiceStudio.Page.allCases, id: \.self, selection: $state.page) { page in
                    Label(page.rawValue, systemImage: page.icon).padding(.vertical, 5).tag(page)
                }.listStyle(.sidebar).frame(width: 160)
                Divider()
                ScrollView {
                    VStack(alignment: .leading, spacing: 14) {
                        if let info = studio.message ?? studio.preview.errorText {
                            Text(info).foregroundStyle(.secondary).textSelection(.enabled)
                        }
                        switch studio.page {
                        case .library: library
                        case .clone, .design: VoiceCreationPane(studio: studio)
                        case .cast: VoiceCastingPane(studio: studio)
                        case .versions: VoiceVersionsPane(studio: studio)
                        }
                    }.frame(maxWidth: .infinity, alignment: .leading).padding(22)
                }
            }.disabled(studio.busy || studio.model.switchingVoice || studio.recorder.purpose != nil)
        }
        .task { studio.run("读取声音库…") { try await studio.refresh() } }
        .onChange(of: studio.section) { _, _ in studio.stopListening() }
        .onDisappear { studio.leave() }
        .onChange(of: studio.model.switchingVoice) { _, switching in
            if !switching { studio.run("刷新项目引用…") { try await studio.refresh() } }
        }
        .onChange(of: studio.page) { _, _ in
            studio.stopListening()
            studio.preview.errorText = nil
            if studio.page != .library { studio.message = nil }
        }
    }

    @ViewBuilder private var library: some View {
        @Bindable var state = studio
        SegmentPicker(options: VoiceStudio.Section.allCases, selection: $state.section, label: \.rawValue)
        switch studio.section {
        case .mine: VoiceLibraryPane(studio: studio)
        case .builtin: BuiltinVoicePane(studio: studio)
        }
    }
}
