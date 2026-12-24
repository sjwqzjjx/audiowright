// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AppKit
import SwiftUI

/// 第 ③ 步：正文语言、旁白声音（可试听）、单人朗读 / 多人演播、项目保存位置。
struct ImportVoiceStep: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let store: ImportStore

    var body: some View {
        // 内容比向导高（声音卡片 + 朗读方式 + 保存位置）：可滚动，页头页脚不被挤出去
        ScrollView {
            content.padding(.trailing, 6)
        }
        .scrollIndicators(.automatic)
    }

    private var content: some View {
        VStack(alignment: .leading, spacing: 18) {
            HStack(spacing: 16) {
                LabeledField(label: "正文语言") {
                    SegmentPicker(options: ["zh", "en"],
                                  selection: Binding(get: { store.language }, set: { store.language = $0 }),
                                  label: { $0 == "en" ? "English" : "中文" })
                }
                Spacer()
                summary
            }
            LabeledField(label: "旁白声音（全书都用它，之后可在检查器里换）") {
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 230), spacing: 10)], spacing: 10) {
                    ForEach(VoiceCatalog.narrators(for: store.language)) { v in
                        VoicePickCard(voice: v, store: store)
                    }
                }
            }
            if let error = model.voicePreview.errorText {
                Text(error).font(.system(size: 11.5)).foregroundStyle(p.red)
            }
            NarrationChoice(store: store)
            location
            if case .failed(let message) = store.phase {
                Text("没有建成：\(message)").font(.system(size: 12)).foregroundStyle(p.red)
            } else if store.phase == .cancelled {
                Text("已取消，没有留下文件。").font(.system(size: 12)).foregroundStyle(p.text3)
            }
        }
    }

    private var summary: some View {
        VStack(alignment: .trailing, spacing: 3) {
            Text("\(store.narratedChapterCount) 章 · \(Format.wan(store.narratedChars))").font(.system(size: 13, weight: .semibold))
            Text(store.narrationMode == .multi ? "点“开始制作”后进入制作页，在“选角”页开始选角，不会自动合成"
                 : "点“开始制作”后进入制作页，当前章自动开始合成").font(.system(size: 11.5)).foregroundStyle(p.text3)
        }
    }

    private var location: some View {
        HStack(spacing: 10) {
            AWIcon("storage-location", size: 18).foregroundStyle(p.glyph)
            VStack(alignment: .leading, spacing: 3) {
                Text("保存位置").font(.system(size: 13, weight: .medium))
                Text(store.destinationURL.path).font(.system(size: 11.5).monospaced()).foregroundStyle(p.text2)
                    .lineLimit(1).truncationMode(.middle)
            }
            Spacer()
            Button("更改…", action: chooseDirectory).buttonStyle(GhostButtonStyle())
        }
        .awCard()
    }

    private func chooseDirectory() {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.canCreateDirectories = true
        panel.prompt = "选这里"
        panel.directoryURL = store.destinationDirectory
        if panel.runModal() == .OK, let url = panel.url { store.destinationDirectory = url }
    }
}

/// 可点选的声音小卡片：头像、名字、说明、试听按钮。试听的同时也选中，免得听完满意却仍用着默认声音。
struct VoicePickCard: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let voice: VoiceOption
    let store: ImportStore

    private var selected: Bool { store.voiceID == voice.id }

    var body: some View {
        let preview = model.voicePreview
        HStack(spacing: 10) {
            VoiceAvatar(voice: voice, size: 34)
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 5) {
                    Text(voice.name).font(.system(size: 13.5, weight: .semibold))
                    if selected {
                        Image(systemName: "checkmark.circle.fill").font(.system(size: 12)).foregroundStyle(p.selText)
                    }
                }
                Text(voice.detail).font(.system(size: 11.5)).foregroundStyle(p.text2).lineLimit(1)
            }
            Spacer(minLength: 4)
            if preview.loadingID == voice.id {
                ProgressView().controlSize(.small).frame(width: 28, height: 28)
            } else {
                AuditionButton(isPlaying: preview.playingID == voice.id, size: 28, help: "试听 \(voice.name)") {
                    store.voiceID = voice.id
                    preview.toggle(voiceID: voice.id, language: store.language)
                }
            }
        }
        .padding(10)
        .background(RoundedRectangle(cornerRadius: 11).fill(selected ? p.selFill : p.card))
        .overlay(RoundedRectangle(cornerRadius: 11)
            .strokeBorder(selected ? p.selText.opacity(0.5) : p.line, lineWidth: selected ? 1.5 : 1))
        .contentShape(Rectangle())
        .onTapGesture { store.voiceID = voice.id }
        .accessibilityAddTraits(selected ? [.isSelected] : [])
    }
}

/// 声音头像：角色色圆球 + 名字首字母。
struct VoiceAvatar: View {
    @Environment(\.palette) private var p
    let voice: VoiceOption
    var size: CGFloat = 30

    var body: some View {
        Text(String(voice.name.prefix(1)))
            .font(.system(size: size * 0.42, weight: .semibold)).foregroundStyle(.white)
            .frame(width: size, height: size)
            .background(Circle().fill(p.role(voice.colorIndex).gradient))
    }
}
