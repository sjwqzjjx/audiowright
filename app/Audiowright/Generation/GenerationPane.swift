// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AVFoundation
import AWInference
import AWInferenceProtocol
import SwiftUI
import UniformTypeIdentifiers

/// 宿主只为已采纳的建议展示。打开面板和试听都不会生成或写入素材库。
struct GenerationPane: View {
    let model: AppModel
    private let mode: GenerationMode
    private let onGenerated: (URL, String, String) -> Void
    @Environment(\.dismiss) private var dismiss

    @State private var description: String
    @State private var seconds: Int
    @State private var seed = String(UInt32.random(in: 0 ... .max))
    @State private var choosingFolder = false
    @AppStorage("generationModelsRoot") private var modelsRoot = ""
    @State private var running: Task<Void, Never>?
    @State private var output: GeneratedAudio?
    @State private var player: AVAudioPlayer?
    @State private var message: String?

    init(model: AppModel, prompt: String, music: Bool, onGenerated: @escaping (URL, String, String) -> Void) {
        self.model = model
        mode = music ? .music : .soundEffect
        self.onGenerated = onGenerated
        _description = State(initialValue: prompt)
        _seconds = State(initialValue: music ? 30 : 5)
    }

    private var blockedReason: String? {
        guard model.client != nil else { return "本机推理服务不可用，可从素材库选择或导入音频。" }
        return MemoryBudget.generationBlockReason(mode, limitMB: model.configBox.value.memoryLimitMB,
                                                  physicalMemoryBytes: ProcessInfo.processInfo.physicalMemory)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Label(mode == .music ? "本机生成配乐" : "本机生成音效",
                      systemImage: mode == .music ? "music.note" : "waveform")
                    .font(.headline)
                Spacer()
                Button("关闭") { cancel(); dismiss() }.keyboardShortcut(.cancelAction)
            }
            if let output {
                review(output)
            } else if let blockedReason {
                Text(blockedReason).foregroundStyle(.secondary)
            } else {
                Text("\(mode.model) · 需 \(MemoryBudget.generationPeakMB(mode) + MemoryBudget.playbackReserveMB) MB 预算（含播放预留）")
                    .font(.callout).foregroundStyle(.secondary)
                editor.disabled(running != nil)
                if running != nil {
                    HStack {
                        ProgressView().controlSize(.small)
                        Text("正在本机生成，内存紧张时会停止…")
                        Spacer()
                        Button("取消生成") { running?.cancel() }
                    }
                } else {
                    Button("生成候选") { generate() }
                        .buttonStyle(.borderedProminent)
                        .disabled(description.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }
            if let message {
                Text(message).foregroundStyle(.secondary).textSelection(.enabled)
            }
        }
        .padding(20)
        .frame(width: 540)
        .fileImporter(isPresented: $choosingFolder, allowedContentTypes: [.folder]) { result in
            if case .success(let url) = result { modelsRoot = url.path }
        }
        .onDisappear { cancel() }
        .onChange(of: model.project.map(ObjectIdentifier.init)) { _, _ in cancel(); dismiss() }
    }

    private var editor: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("素材库中没有合适的声音时再生成。仅使用已安装的模型，不会下载或上传文本。")
                .font(.callout).foregroundStyle(.secondary)
            TextField(mode == .music ? "描述乐器、节奏和氛围" : "描述声音、动作和环境，建议使用英文",
                      text: $description, axis: .vertical)
                .lineLimit(2...5)
            ViewThatFits(in: .horizontal) {
                HStack { duration; Spacer(); seedEditor }
                VStack(alignment: .leading) { duration; seedEditor }
            }
            HStack {
                Button("选择模型缓存…") { choosingFolder = true }
                if modelsRoot.isEmpty {
                    Text("使用推理设置中的目录").foregroundStyle(.secondary)
                } else {
                    Text(modelsRoot).truncationMode(.middle).lineLimit(1).help(modelsRoot)
                    Button("恢复默认") { modelsRoot = "" }
                }
            }.controlSize(.small)
        }
    }

    private var duration: some View {
        Stepper("时长 \(seconds) 秒", value: $seconds, in: mode.seconds).fixedSize()
    }

    private var seedEditor: some View {
        HStack {
            Text("种子")
            TextField("0–4294967295", text: $seed).monospacedDigit().frame(width: 112)
            Button("随机种子", systemImage: "dice") { seed = String(UInt32.random(in: 0 ... .max)) }
                .labelStyle(.iconOnly).help("随机种子")
        }
    }

    @ViewBuilder private func review(_ audio: GeneratedAudio) -> some View {
        Text(description).lineLimit(3)
        Text("音频 \(audio.metadata.audioSeconds, specifier: "%.1f") 秒 · 用时 \(audio.metadata.wallSeconds, specifier: "%.1f") 秒 · 种子 \(seed)")
            .monospacedDigit()
        Text(audio.metadata.modelVersion).font(.caption).foregroundStyle(.secondary)
            .lineLimit(1).truncationMode(.middle).textSelection(.enabled)
        HStack {
            Button(player == nil ? "试听" : "停止") { togglePlayback(audio) }
            Button("重新编辑") { cancel() }
            Spacer()
            Button(mode == .music ? "使用这段配乐" : "使用这段音效") {
                stopPreview()
                do {
                    try audio.handOff(onGenerated: onGenerated)
                    output = nil
                    message = nil
                } catch {
                    message = "无法保存候选，请检查磁盘可用空间和写入权限。"
                }
            }.buttonStyle(.borderedProminent)
        }
    }

    private func generate() {
        guard let client = model.client, running == nil else { return }
        guard let seed = UInt32(seed) else {
            message = "种子应为 0 到 4294967295 之间的整数。"
            return
        }
        message = nil
        let request = GenerationRequest(mode: mode, prompt: description, seconds: seconds, seed: seed,
                                        modelsRoot: modelsRoot.isEmpty ? nil : modelsRoot)
        running = Task { @MainActor in
            defer { running = nil }
            do throws(InferenceError) {
                let audio = try await client.generate(request)
                if !Task.isCancelled { output = audio }
            } catch {
                if !Task.isCancelled { message = error.message }
            }
        }
    }

    private func togglePlayback(_ audio: GeneratedAudio) {
        guard player == nil else { stopPreview(); return }
        model.player?.pause()
        model.preview.stop()
        model.voicePreview.stop()
        do {
            let preview = try AVAudioPlayer(data: audio.wav)
            guard preview.play() else { message = "无法启动试听。"; return }
            player = preview
            message = nil
            Task { @MainActor in
                while preview.isPlaying { try? await Task.sleep(for: .milliseconds(150)) }
                if player === preview { player = nil }
            }
        } catch {
            message = "无法试听这段音频，请重新生成。"
        }
    }

    private func stopPreview() {
        player?.stop()
        player = nil
    }

    private func cancel() {
        running?.cancel()
        stopPreview()
        output = nil
        message = nil
    }
}
