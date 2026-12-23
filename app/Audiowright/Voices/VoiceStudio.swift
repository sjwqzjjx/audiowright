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
    let model: AppModel
    var page = Page.library
    var draft = VoiceDraft()
    let recorder = VoiceRecorder()
    var records: [VoiceRecord] = []
    var selected: String?
    var referenced: [String] = []
    var message: String?
    var progress: String?
    var cancellable = true
    var health = VoiceVaultHealth()
    @ObservationIgnored private var work: Task<Void, Never>?
    /// 当前这次操作。停止后旧操作即使迟迟不返回，也不能再改界面状态或释放新操作的暂停。
    @ObservationIgnored private var token = UUID()
    @ObservationIgnored private var endHold: (() -> Void)?

    init(_ model: AppModel) { self.model = model }
    var client: InferenceClient {
        get throws {
            guard let client = model.client else { throw StudioFailure("请连接本机推理服务。") }
            return client
        }
    }
    var root: URL { URL(fileURLWithPath: model.settings.serviceConfig.modelsRoot, isDirectory: true) }
    var preview: VoicePreview { model.voicePreview }
    var busy: Bool { progress != nil }
    var active: VoiceRecord? { records.first { $0.id == selected } }
    var missing: [String] {
        referenced.filter { id in id.hasPrefix("clone:") && !records.contains { $0.id == id && $0.isUsable } }
    }

    func refresh() async throws {
        let project = model.project?.project
        let result = try await Task.detached {
            (try VoiceVault.shared.list(), try project?.referencedVoiceIds() ?? [], try VoiceVault.shared.health())
        }.value
        try Task.checkCancellation()
        records = result.0.sorted { $0.createdAt > $1.createdAt }
        referenced = result.1
        health = result.2
        if active == nil { selected = records.first?.id }
        VoiceCatalog.update(records)
        model.voiceLibraryVersion += 1
    }

    func run(_ title: String, hold: Bool = false, temporary: URL? = nil, cancellable: Bool = true,
             _ op: @escaping @MainActor () async throws -> Void) {
        guard !busy else { return }
        preview.stop()
        preview.errorText = nil
        self.cancellable = cancellable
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

    func record(_ purpose: VoiceRecorder.Purpose) {
        if let current = recorder.purpose, let url = recorder.finish() {
            run("正在处理录音…", hold: true, temporary: url) { [self] in
                if current == .statement { try await draft.verify(url, root: root) }
                else { try await draft.load(url, root: root, recorded: true) }
            }
        } else {
            model.player?.stop()
            run("准备录音…") { [self] in try await recorder.begin(purpose) }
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
            draft = VoiceDraft()
            message = "已保存第 \(saved.revision) 版。现有项目保留原声音，可在全书试配中预览替换。"
        }
    }
}

struct VoiceStudioView: View {
    @Environment(\.dismiss) private var dismiss
    @State private var studio: VoiceStudio
    init(model: AppModel) { _studio = State(initialValue: VoiceStudio(model)) }

    var body: some View {
        @Bindable var state = studio
        VStack(spacing: 0) {
            HStack {
                Label("声音工作室", systemImage: "waveform").font(.title2.bold())
                Spacer()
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
                Button("完成") { dismiss() }.keyboardShortcut(.cancelAction)
                    .disabled(studio.recorder.purpose != nil)
            }.padding()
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
                        case .library: VoiceLibraryPane(studio: studio)
                        case .clone, .design: VoiceCreationPane(studio: studio)
                        case .cast: VoiceCastingPane(studio: studio)
                        case .versions: VoiceVersionsPane(studio: studio)
                        }
                    }.frame(maxWidth: .infinity, alignment: .leading).padding(22)
                }
            }.disabled(studio.busy || studio.model.switchingVoice || studio.recorder.purpose != nil)
        }
        .frame(minWidth: 820, idealWidth: 930, minHeight: 580, idealHeight: 660)
        .interactiveDismissDisabled(studio.recorder.purpose != nil)
        .task { studio.run("读取声音库…") { try await studio.refresh() } }
        .onDisappear { studio.stop() }
        .onChange(of: studio.model.switchingVoice) { _, switching in
            if !switching { studio.run("刷新项目引用…") { try await studio.refresh() } }
        }
        .onChange(of: studio.page) { _, _ in
            studio.preview.stop()
            studio.preview.errorText = nil
            if studio.page != .library { studio.message = nil }
        }
        .voiceSwitchAlert(studio.model)
    }
}
