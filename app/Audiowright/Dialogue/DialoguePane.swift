// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AVFoundation
import AWCore
import AWInferenceProtocol
import SwiftUI
import UniformTypeIdentifiers

struct DialoguePane: View {
    let model: AppModel

    var body: some View {
        if let store = model.project, let chapter = store.selectedChapterID {
            DialogueEditor(model: model, context: DialogueProject(project: store.project, url: store.url, chapter: chapter,
                                                                       fallback: store.voiceID))
                .id("\(store.url.path)-\(chapter)-\(store.voiceID)")
        } else {
            ContentUnavailableView("请先选择一章", systemImage: "text.bubble")
        }
    }
}

private struct DialogueEditor: View {
    let model: AppModel
    let context: DialogueProject
    @State private var scenes: [DialogueScene] = []
    @State private var selected = 0
    @State private var start = 0
    @State private var end = 0
    @State private var master: DialogueMaster?
    @State private var limits = DialogueLimits()
    @State private var notice: String?
    @State private var operation: Task<Void, Never>?
    @State private var player: AVAudioPlayer?
    @State private var playback: Task<Void, Never>?
    @State private var highlight: Int?
    @State private var showLimits = false
    @State private var showImport = false
    @State private var showAdvanced = false
    /// 等用户确认费用的云端重新合成。
    @State private var paid: PaidLine?

    /// 等用户确认的去标记说明。
    @State private var markers: String?

    private struct PaidLine {
        let index: Int
        let summary: String
    }

    private var scene: DialogueScene? { scenes.indices.contains(selected) ? scenes[selected] : nil }
    private var ids: [Int64] {
        guard let scene, start <= end, scene.rows.indices.contains(end) else { return [] }
        return scene.rows[start...end].map(\.id)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Label("实验功能：把一段对白单独导出成 WAV 和字幕，不会进入正文、混音或有声书导出。", systemImage: "flask")
                .font(.callout).foregroundStyle(.secondary)
            HStack {
                if let scene { selection(scene) }
                Spacer()
                if operation != nil {
                    ProgressView().controlSize(.small)
                    Button("取消") { operation?.cancel() }
                } else {
                    Button("刷新", systemImage: "arrow.clockwise") { reload() }
                }
            }
            if scene == nil {
                ContentUnavailableView("本章暂无连续台词", systemImage: "text.bubble")
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                if let scene, DialogueProject.hasMarkers(scene.rows) {
                    HStack {
                        Text("朗读稿里写着 [对话] 标记，会被念出来。").foregroundStyle(.orange)
                        Button("从朗读稿去掉…") { askMarkers() }.disabled(operation != nil)
                    }.font(.callout)
                }
                controls.disabled(operation != nil)
                if showAdvanced { advanced.disabled(operation != nil) }
                if let master {
                    Text(DialogueMaster.defaultReason(master.lines, budgetMB: model.settings.serviceConfig.memoryLimitMB))
                        .font(.callout).foregroundStyle(.secondary)
                    list(master)
                    playerBar(master).disabled(operation != nil)
                } else {
                    Text("先在正文生成所选台词，再点“拼成一段”。停顿、静音裁剪和音量与正文播放一致，可保留穿插的短旁白。")
                    Spacer()
                }
            }
            if let notice { Text(notice).foregroundStyle(.secondary).textSelection(.enabled).lineLimit(3) }
        }
        .task { reload() }
        .onDisappear { operation?.cancel(); stop() }
        .onChange(of: model.voiceLibraryVersion) { _, _ in operation?.cancel(); stop(); master = nil }
        .confirmationDialog("仅导入已获授权的母带。将按同名 JSON 的字时间戳切句，并在本机逐句识别。",
                            isPresented: $showImport) {
            Button("确认有权使用并选择 WAV") {
                let panel = NSOpenPanel()
                panel.allowedContentTypes = [.wav]
                panel.allowsMultipleSelection = false
                panel.message = "请选择与当前朗读稿一致、旁边有同名 JSON 对齐表的单声道 WAV。"
                if panel.runModal() == .OK, let url = panel.url { perform(.importFile(url)) }
            }
        }
        .alert("去掉本章朗读稿里的标记？", isPresented: Binding(get: { markers != nil }, set: { if !$0 { markers = nil } }),
               presenting: markers) { summary in
            Button("去掉标记") { removeMarkers(confirmed: summary) }
            Button("取消", role: .cancel) {}
        } message: { Text($0) }
        .alert("重新合成会再次计费", isPresented: Binding(get: { paid != nil }, set: { if !$0 { paid = nil } }),
               presenting: paid) { item in
            Button("重新合成这一句") { resynthesize(item.index, confirmed: item.summary) }
            Button("取消", role: .cancel) {}
        } message: { Text($0.summary) }
    }

    private func selection(_ scene: DialogueScene) -> some View {
        HStack {
            Picker("场景", selection: Binding(get: { selected }, set: { select($0) })) {
                ForEach(scenes.indices, id: \.self) { i in Text(scenes[i].title).tag(i) }
            }.frame(maxWidth: 220)
            Picker("从", selection: Binding(get: { start }, set: {
                start = $0
                end = max(end, start)
                perform(.open)
            })) {
                ForEach(scene.rows.indices, id: \.self) { i in label(scene.rows[i]).tag(i) }
            }.frame(maxWidth: 240)
            Picker("到", selection: Binding(get: { end }, set: { end = $0; perform(.open) })) {
                ForEach(scene.rows.indices.dropFirst(start), id: \.self) { i in label(scene.rows[i]).tag(i) }
            }.frame(maxWidth: 240)
        }.disabled(operation != nil)
    }

    private func label(_ row: SegmentInfo) -> Text { Text("\(row.idx+1)  \(row.textSpoken.prefix(16))") }

    private var controls: some View {
        HStack {
            Button(master == nil ? "拼成一段" : "重新拼接") { perform(.assemble) }
            Button("同步正文改动") { perform(.sync(nil)) }.disabled(master == nil)
            Button("逐句质检") { perform(.review) }.disabled(master == nil)
                .help("在本机识别每一句，标出可能读错的句子。不会改动声音。")
            Toggle("高级", isOn: $showAdvanced).toggleStyle(.button)
            Spacer()
            Button("撤销", systemImage: "arrow.uturn.backward") { perform(.move(-1)) }
            Button("重做", systemImage: "arrow.uturn.forward") { perform(.move(1)) }
        }.controlSize(.small)
    }

    private var advanced: some View {
        VStack(alignment: .leading, spacing: 8) {
            Stepper("错读超过 \(Int(limits.percent))% 时标出", value: $limits.percent, in: 0...100)
            Divider()
            HStack {
                Text("导入外部母带").fontWeight(.medium)
                Button("选择 WAV…") { showImport = true }
            }
            Text("""
                供已有整段录音或合成音频、并会使用强制对齐工具的用户。App 内没有对齐功能，需要两份同名文件放在一起：
                · 单声道 PCM WAV，不超过三分钟，内容与所选朗读稿逐字一致
                · JSON：sha256（WAV 的摘要）、texts（每句文字）、marks（每句的字，含 48 kHz 帧号 start / end）、joins（可为空对象）
                导入后会逐句质检，不合格的切片换用正文成品。
                """).font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
            HStack {
                Stepper("切点高于 \(Int(limits.silence)) dB", value: $limits.silence, in: -80...0)
                Stepper("时长相差 \(limits.duration, specifier: "%.1f") 倍及以上", value: $limits.duration, in: 1.1...5, step: 0.1)
                Button("恢复默认") { limits = DialogueLimits() }
            }
            Text("切点和时长只用于导入的母带。").font(.caption).foregroundStyle(.secondary)
        }
        .padding(10).controlSize(.small)
        .background(.quaternary.opacity(0.4), in: RoundedRectangle(cornerRadius: 8))
    }

    private func list(_ value: DialogueMaster) -> some View {
        let times = value.timeline
        return ScrollViewReader { proxy in
            List(value.lines.indices, id: \.self) { i in
                HStack {
                    Text(String(format: "%.2f – %.2f", Double(times[i])/48000, Double(times[i+1])/48000))
                        .monospacedDigit().foregroundStyle(.secondary).frame(width: 116, alignment: .leading)
                    VStack(alignment: .leading, spacing: 3) {
                        Text("\(value.lines[i].role)  ·  \(value.lines[i].text)").lineLimit(2)
                        if let reason = value.flags[i] {
                            Text("需要复听 · \(reason)").font(.caption).foregroundStyle(.orange)
                        }
                        if value.lines[i].parameters["model"] == DialogueProject.unknown {
                            Text("早期版本生成，模型与种子未知").font(.caption).foregroundStyle(.secondary)
                        }
                        if value.transcripts.indices.contains(i), !value.transcripts[i].isEmpty {
                            Text("识别结果 · \(value.transcripts[i])").font(.caption).foregroundStyle(.secondary).lineLimit(1)
                        }
                    }
                    Spacer()
                    if value.flags[i] != nil {
                        Button("已听过") { perform(.acknowledge(i)) }.help("听过没有问题，去掉标记")
                        Button("重新合成") { resynthesize(i) }.help("换一版，正文里的这一句也会更新")
                    }
                    Button("听本句") { listen(value, line: i) }
                    if i > 0 { Button("听衔接") { listen(value, line: i, boundary: true) } }
                    if !value.isAssembled {
                        if i > 0 { Button("听原切点") { listen(value, line: i, boundary: true, original: true) } }
                        Button("换正文成品") { perform(.sync(i)) }
                    }
                }
                .disabled(operation != nil)
                .buttonStyle(.borderless)
                .contextMenu { Button("重新合成这一句") { resynthesize(i) }.disabled(operation != nil) }
                .listRowBackground(highlight == i ? Color.accentColor.opacity(0.15) : Color.clear)
                .id(i)
            }
            .onChange(of: highlight) { _, index in if let index { proxy.scrollTo(index, anchor: .center) } }
        }
    }

    private func playerBar(_ value: DialogueMaster) -> some View {
        HStack {
            Button(player == nil ? "播放对白" : "停止", systemImage: player == nil ? "play.fill" : "stop.fill") {
                if player == nil { listen(value) } else { stop() }
            }
            Text("\(value.lines.count) 句 · \(value.review.count) 句需要复听")
            Text("独立副本，不改动正文").foregroundStyle(.secondary)
            Spacer()
            Button("导出 WAV 和字幕…") {
                let panel = NSSavePanel()
                panel.nameFieldStringValue = "场景对白"
                panel.message = "选择一个新文件夹名称，保存当前版本与同步字幕。"
                if panel.runModal() == .OK, let url = panel.url { perform(.export(url)) }
            }
        }
    }

    private func reload() {
        guard operation == nil else { return }
        stop()
        let focus = model.project?.selectedSegmentID
        operation = Task {
            do {
                let items = try await Task.detached { try context.scenes() }.value
                try Task.checkCancellation()
                scenes = items
                master = nil
                operation = nil
                if !items.isEmpty {
                    select(items.firstIndex { $0.rows.contains { $0.id == focus } } ?? 0)
                }
            } catch { notice = error.localizedDescription; operation = nil }
        }
    }

    private func select(_ index: Int) {
        selected = index
        guard let scene else { return }
        let range = scene.selection(focus: model.project?.selectedSegmentID)
        start = range.lowerBound
        end = range.upperBound
        perform(.open)
    }

    private enum Action: Sendable {
        case open, assemble, review, sync(Int?), acknowledge(Int), move(Int), importFile(URL), export(URL)
        var needsClips: Bool {
            switch self {
            case .assemble, .sync, .review, .importFile, .export: true
            default: false
            }
        }
        var checksAudio: Bool {
            switch self {
            case .review, .importFile: true
            default: false
            }
        }
    }

    private func perform(_ action: Action) {
        guard operation == nil, let scene else { return }
        stop()
        if case .open = action { master = nil }
        let ids = ids, context = context, thresholds = limits, value = master
        let models = URL(fileURLWithPath: model.settings.serviceConfig.modelsRoot)
        let executable = VoiceCapture.executable
        notice = action.checksAudio ? Self.reviewNotice(action, value) : nil
        operation = Task {
            let renderer = model.renderer
            var held = false
            defer {
                if held { renderer?.endReadbackHold() }
                operation = nil
            }
            do {
                if action.checksAudio {
                    model.voicePreview.stop()
                    model.player?.stop()
                    model.preview.stop()
                    if let renderer {
                        guard !renderer.isHeldForReadback else { throw DialogueError("请先结束其他回听任务。") }
                        held = true
                        guard await renderer.beginReadbackHold() else { throw DialogueError("请等当前合成结束。") }
                    }
                    _ = try? await model.client?.unloadIdleWorkers()
                }
                try Task.checkCancellation()
                let task = Task.detached {
                    try await Self.process(action, context: context, scene: scene.id, ids: ids, value: value,
                                           limits: thresholds, executable: executable, models: models)
                }
                let result = try await withTaskCancellationHandler { try await task.value } onCancel: { task.cancel() }
                try Task.checkCancellation()
                master = result
                if let result, !result.transcripts.isEmpty { limits = result.limits }
                notice = nil
                if case .export = action { notice = "已导出当前对白和同步字幕。" }
            } catch {
                notice = Task.isCancelled ? "操作已取消。" : (error as? InferenceError)?.message ?? error.localizedDescription
            }
        }
    }

    private static func reviewNotice(_ action: Action, _ value: DialogueMaster?) -> String {
        if case .review = action, value?.isAssembled == true { return "正在本机逐句识别，读错的句子会标出来…" }
        return "正在本机逐句识别，不合格的切片会换用正文成品…"
    }

    private func askMarkers() {
        guard operation == nil else { return }
        let context = context, price = model.settings.volcPriceMicro
        operation = Task {
            defer { operation = nil }
            do { markers = try await Task.detached { try context.markerSummary(price: price) }.value }
            catch { notice = CoreErrorText.message(error) }
        }
    }

    private func removeMarkers(confirmed: String) {
        guard operation == nil, let store = model.project else { return }
        stop()
        let context = context, price = model.settings.volcPriceMicro
        operation = Task {
            do {
                if let changed = try await Task.detached(operation: {
                    try context.removeMarkers(confirmed: confirmed, price: price)
                }).value {
                    markers = changed
                    operation = nil
                    return
                }
                await store.refreshAfterStaleChange()
                model.afterEdit()
                operation = nil
                reload()
            } catch { notice = CoreErrorText.message(error); operation = nil }
        }
    }

    /// 换一版：正文里的这一句重新合成，完成后把新成品同步到这段对白。云端声音先确认费用，
    /// 确认期间声音、字数或单价变了要重新确认。
    private func resynthesize(_ index: Int, confirmed: String? = nil) {
        guard operation == nil, let scene, let value = master, let renderer = model.renderer else {
            if model.renderer == nil { notice = "合成还没有启动，请稍后再试。" }
            return
        }
        stop()
        let ids = ids, context = context, line = value.lines[index], price = model.settings.volcPriceMicro
        notice = "正在重新合成这一句…"
        operation = Task {
            defer { operation = nil }
            do {
                let id = try await Task.detached { try context.segment(of: line, in: ids) }.value
                if let summary = try await Task.detached(operation: { try context.charge(for: id, price: price) }).value, summary != confirmed {
                    paid = PaidLine(index: index, summary: summary)
                    notice = nil
                    return
                }
                try await context.resynthesize(id, replacing: line.renderKey, renderer: renderer)
                let limits = limits
                let task = Task.detached {
                    try await Self.process(.sync(nil), context: context, scene: scene.id, ids: ids, value: value,
                                           limits: limits, executable: VoiceCapture.executable, models: URL(fileURLWithPath: "/"))
                }
                master = try await task.value
                notice = "已换成新的一版，请听一听。"
            } catch {
                notice = Task.isCancelled ? "已停止等待。新的声音生成后，点“同步正文改动”。" : error.localizedDescription
            }
        }
    }

    nonisolated private static func process(_ action: Action, context: DialogueProject, scene: Int64, ids: [Int64],
                                            value: DialogueMaster?, limits: DialogueLimits, executable: URL,
                                            models: URL) async throws -> DialogueMaster? {
        if case .open = action {
            guard let saved = try context.archive(scene: scene, ids: ids).load() else { return nil }
            try DialogueProject.authorize(saved.lines)
            return saved
        }
        if case .move(let delta) = action {
            return try context.archive(scene: scene, ids: ids).move(delta) { try DialogueProject.authorize($0.lines) }
        }
        let batch = try context.batch(scene: scene, ids: ids, audio: action.needsClips)
        let current: DialogueMaster
        switch action {
        case .open, .move: return nil
        case .assemble:
            current = try .assembled(batch.lines, clips: batch.clips, leads: batch.leads)
        case .importFile(let url):
            current = try DialogueAlignment.load(url, lines: batch.lines)
        case .export(let folder):
            guard let value, value.isCurrent(batch.lines, leads: batch.leads) else {
                throw DialogueError("正文或句间停顿有改动，请先点“同步正文改动”。")
            }
            try DialogueProject.export(value, to: folder, replacing: true)
            return value
        case .sync(let index):
            guard var updated = value else { throw DialogueError("请先拼成一段。") }
            try updated.sync(batch.lines, clips: batch.clips, leads: batch.leads, force: index)
            current = updated
        case .acknowledge(let index):
            guard var updated = value, updated.lines == batch.lines else { throw DialogueError("请先同步正文改动。") }
            updated.acknowledge(index)
            current = updated
        case .review:
            guard let value, value.lines == batch.lines else { throw DialogueError("请先同步正文改动。") }
            current = value
        }
        let result = action.checksAudio
            ? try await DialogueProject.review(current, clips: batch.clips, leads: batch.leads, limits: limits, executable: executable, models: models)
            : current
        try context.commit(result, scene: scene, ids: ids)
        return result
    }

    private func stop() {
        playback?.cancel()
        playback = nil
        player?.stop()
        player = nil
        highlight = nil
    }

    private func listen(_ value: DialogueMaster, line: Int? = nil, boundary: Bool = false, original: Bool = false) {
        stop()
        model.player?.stop()
        model.voicePreview.stop()
        model.preview.stop()
        let t = original ? value.cuts : value.timeline
        let center = t[line ?? 0] + (original || !boundary ? 0 : value.leads[line ?? 0])
        let begin = boundary ? max(0, center-48_000) : center
        let finish = boundary ? min(t.last!, center+48_000) : line.map { t[$0+1] } ?? t.last!
        playback = Task {
            do {
                let data = try await Task.detached {
                    try DialogueProject.authorize(original ? value.source : value.lines)
                    let pcm = original ? value.original : value.samples
                    return pcm[begin..<finish].withUnsafeBytes { WAV.float32(Data($0), sampleRate: 48_000) }
                }.value
                try Task.checkCancellation()
                let audio = try AVAudioPlayer(data: data)
                guard audio.play() else { throw DialogueError("播放设备不可用。") }
                player = audio
                while audio.isPlaying {
                    let frame = begin + Int(audio.currentTime * 48_000)
                    highlight = value.lines.indices.first { (t[$0]..<t[$0+1]).contains(frame) }
                    try await Task.sleep(for: .milliseconds(40))
                }
            } catch {
                if !Task.isCancelled { notice = error.localizedDescription }
            }
            if !Task.isCancelled { player = nil; highlight = nil }
        }
    }
}
