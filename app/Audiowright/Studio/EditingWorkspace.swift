// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 精修窗口只编辑当前章节。左边用同一套分页数据选句，右边的工具共用选区和历史。
struct EditingWorkspace: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var session: EditingSession
    @State private var tab = 0
    @State private var readback = false
    /// 打开回听时快照的句子 ID：渲染事件改写选区里的句子状态时，回听列表不重载。
    @State private var readbackIDs: [Int64] = []

    init(store: ProjectStore) {
        _session = State(initialValue: EditingSession(store))
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Text("精修").font(.headline)
                Text(session.store.selectedChapter?.displayTitle ?? "").foregroundStyle(.secondary).lineLimit(1)
                Spacer()
                Button("逐句回听") {
                    readbackIDs = session.selection.map(\.id)
                    readback = true
                }
                    .disabled(session.selected == nil)
                    .help("检查选区内已生成的音频，未划选时检查当前句")
                historyButton(redo: false)
                historyButton(redo: true)
                Button("完成") { dismiss() }.keyboardShortcut(.cancelAction)
            }.padding(16)
            if let notice = session.history?.notice {
                HStack(spacing: 8) {
                    Label(notice, systemImage: "exclamationmark.triangle")
                        .font(.callout).foregroundStyle(.orange)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    Button("知道了") { Task { await session.dismissHistoryNotice() } }
                        .controlSize(.small)
                        .help("关掉这条说明，以后不再显示")
                }
                .padding(.horizontal, 16).padding(.bottom, 10)
            }
            Divider()
            HStack(spacing: 0) {
                sentenceList.frame(width: 282)
                Divider()
                VStack(alignment: .leading, spacing: 14) {
                    Picker("工具", selection: $tab) {
                        Text("句子").tag(0)
                        Text("场景与标记").tag(1)
                        Text("发音词典").tag(2)
                        Text("角色与表演").tag(3)
                    }.labelsHidden().pickerStyle(.segmented)
                    ScrollView {
                        VStack(alignment: .leading, spacing: 12) {
                            if tab == 2 { ReadingEditor(session: session) }
                            else if let line = session.selected {
                                switch tab {
                                case 1: SceneEditor(session: session, line: line)
                                case 3: PerformanceEditor(session: session, line: line)
                                default: SentenceEditor(session: session, line: line)
                                }
                            } else { Text("请在左侧选择一句。") }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(2)
                    }
                    if let note = session.message {
                        Text(note).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                }.padding(18)
            }
        }
        .disabled(session.busy)
        .interactiveDismissDisabled(session.busy)
        .frame(width: 808, height: 552)
        .sheet(isPresented: $readback) {
            ReadbackPanel(project: session.store.project, segmentIDs: readbackIDs,
                          properNames: session.store.characters.map(\.name) + session.rules.map(\.term),
                          renderHold: model.readbackRenderHold(),
                          onAudition: { model.pausePlaybackForAudition() }) { id in
                session.current = id
                readback = false
            }
        }
        .task(id: session.current) { await session.load() }
        .onDisappear {
            if let id = session.current {
                session.store.selectedSegmentID = id
                session.store.scrollRequest = id
            }
            model.voicePreview.stop()
        }
    }

    private func historyButton(redo: Bool) -> some View {
        let label = redo ? session.history?.redo : session.history?.undo
        let shortcut = EditingSession.historyShortcut(redo: redo)
        // 点按钮和按快捷键走同一条命令路径
        return Button {
            Task { await session.perform(shortcut, model: model) }
        } label: {
            Label((redo ? "重做" : "撤销") + (label ?? ""), systemImage: redo ? "arrow.uturn.forward" : "arrow.uturn.backward")
        }
        .disabled(label == nil || model.casting?.isRunning == true || model.casting?.applying == true)
        .help(session.historyHelp(redo: redo))
        .keyboardShortcut(shortcut)
    }

    private var sentenceList: some View {
        @Bindable var session = session
        return VStack(spacing: 0) {
            ScrollViewReader { proxy in
                List(selection: $session.current) {
                    ForEach(session.store.segments, id: \.id) { line in
                        VStack(alignment: .leading, spacing: 3) {
                            HStack {
                                Text("第 \(line.idx + 1) 句").monospacedDigit()
                                Text(session.store.character(line.characterId)?.name ?? "")
                                if line.speakerLocked { Image(systemName: "lock.fill") }
                                if session.first == line.id { Text("选区起点") }
                            }.font(.caption).foregroundStyle(.secondary)
                            Text(line.textRaw).lineLimit(2)
                        }.padding(.vertical, 4).tag(line.id).id(line.id)
                    }
                    if session.store.hasMore {
                        ProgressView().controlSize(.small).task { await session.store.loadNextPage() }
                    }
                }.listStyle(.sidebar)
                .onChange(of: session.current, initial: true) { _, id in
                    if let id { proxy.scrollTo(id, anchor: .center) }
                }
            }
            Divider()
            HStack {
                Button(session.first == nil ? "从本句开始选择" : "清除选区") {
                    session.first = session.first == nil ? session.current : nil
                }
                Spacer()
                if let line = session.selected, let id = session.first, let start = session.store.segment(id) {
                    Text("共 \(abs(Int(line.idx) - Int(start.idx)) + 1) 句").monospacedDigit()
                }
            }.controlSize(.small).padding(12)
        }
    }
}

private struct SentenceEditor: View {
    @Environment(AppModel.self) private var model
    let session: EditingSession
    let line: SegmentInfo
    @State private var raw = ""
    @State private var paragraph = ""
    @State private var removing = false

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("原文").font(.headline)
            TextEditor(text: $raw).frame(minHeight: 64, maxHeight: 124)
                .border(Color.secondary.opacity(0.25))
            Text("在要拆开的位置按回车，再保存。拆开的句子保留同一段落和角色。")
                .font(.caption).foregroundStyle(.secondary)
            HStack {
                Button("保存并重新分句") {
                    let id = line.id, text = raw
                    Task {
                        guard !session.busy, model.project === session.store else { return }
                        session.busy = true
                        defer { session.busy = false }
                        if let fresh = await session.store.write({ try $0.updateSegmentText(id: id, newRaw: text) }) {
                            session.current = fresh.first?.id
                            await session.refresh(model)
                        } else { session.message = session.store.banner }
                    }
                }.disabled(raw == line.textRaw || raw.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                Button("并入前一句") { remove(join: true) }.disabled(line.kind == .heading)
                Button("删除本句", role: .destructive) { removing = true }.disabled(line.kind == .heading)
            }
            .confirmationDialog("删除这句后，依赖它的标记将需要重新定位。", isPresented: $removing) {
                Button("删除", role: .destructive) { remove(join: false) }
            }
            if line.spokenOverride { Text("保存原文将重算人工读法。可撤销恢复。").foregroundStyle(.orange) }
            Divider()
            Text("朗读稿").font(.headline)
            Text(line.textSpoken).textSelection(.enabled)
            if line.spokenOverride {
                Button("改用词典读法") {
                    let id = line.id
                    Task { await session.edit(model) { try $0.resetSpoken(id: id) } }
                }
            }
            Divider()
            TextField("在本段前插入新段落", text: $paragraph, axis: .vertical).lineLimit(2...4)
            Button("插入段落") {
                let id = line.id, text = paragraph
                Task {
                    await session.edit(model) { _ = try $0.insertParagraph(before: id, text: text) }
                    if session.message == nil { paragraph = "" }
                }
            }.disabled(line.kind == .heading || paragraph.isEmpty)
            if let info = session.identity {
                Text("正文版本 \(info.version) · \(line.speakerLocked ? "已锁定说话人" : "允许重新选角")")
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
        .onChange(of: line, initial: true) { previous, current in
            if raw.isEmpty || previous.id != current.id || previous.textRaw != current.textRaw { raw = current.textRaw }
        }
    }

    private func remove(join: Bool) {
        let id = line.id
        Task { await session.edit(model) { try $0.removeSentence(id: id, joinPrevious: join) } }
    }
}
