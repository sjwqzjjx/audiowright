// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI
import UniformTypeIdentifiers

struct VoiceLibraryPane: View {
    @Bindable var studio: VoiceStudio
    @State private var revoking: VoiceRecord?
    @State private var erasing: VoiceRecord?
    @State private var rebuilding = false
    @State private var clearing = false
    @State private var importing: VoiceRecord?
    @State private var importURL: URL?
    @State private var reconnect: String?
    @State private var carried = Set<String>()
    @State private var carriedSounds = Set<String>()
    @State private var shareableSounds: [SoundAsset] = []
    @State private var damagedSounds: [String] = []
    @State private var soundFailure: String?

    var body: some View {
        HStack {
            Text("我的声音 · \(studio.mine.count) 个版本").font(.headline)
            Spacer()
            Button("导入声音包…") { inspect() }
            Button("录音克隆") { studio.page = .clone }
            Button("设计声音") { studio.page = .design }.buttonStyle(.borderedProminent)
        }
        notices
        if studio.mine.isEmpty {
            ContentUnavailableView("还没有保存的声音", systemImage: "waveform",
                                   description: Text("录制一段独白、导入已获授权的声音包，或用描述设计新声音。也可以在“内置”里下载现成的声音。"))
                // 滚动列表整体左对齐，空状态要自己撑满宽度才能居中。
                .frame(maxWidth: .infinity)
                .containerRelativeFrame(.vertical) { height, _ in height * 0.6 }
        } else {
            ForEach(studio.mine) { item in
                Button { studio.selected = item.id } label: {
                    HStack {
                        Image(systemName: item.id == studio.selected ? "checkmark.circle.fill" : "circle")
                        Text(item.name).bold()
                        Text("第 \(item.revision) 版 · \(item.language.uppercased())")
                        Spacer()
                        if item.revokedAt != nil { Text("已撤销 · 材料仍在本机").foregroundStyle(.red) }
                        else if unconfirmed(item) { Text("待确认授权").foregroundStyle(.orange) }
                        else if !item.missing.isEmpty { Text("缺少素材").foregroundStyle(.orange) }
                        else if studio.referenced.contains(item.id) { Text("本书正在使用") }
                    }.contentShape(Rectangle())
                }.buttonStyle(.plain)
            }
        }
        if let item = studio.active {
            Divider()
            Text(item.name).font(.headline)
            Text("来源  \(item.source) · \(item.createdAt.formatted())")
            Text(description(item)).foregroundStyle(.secondary).textSelection(.enabled)
            Text(item.transcript).lineLimit(4).textSelection(.enabled)
            Text("指纹  \(item.fingerprint)").font(.caption.monospaced()).textSelection(.enabled)
            if item.isUsable {
                HStack {
                    Button("播放参考音") {
                        studio.playReference(item.id)
                    }
                    Button("克隆试读") { studio.preview.toggle(voiceID: item.id, language: item.language) }
                    Button("导出声音包…") { export(item) }
                    Spacer()
                    Button("撤销授权…", role: .destructive) { revoking = item }
                }
            } else if unconfirmed(item) {
                Text("撤销记录是从备份恢复的。如果在那份备份之后撤销过这个声音，请重新撤销；确认仍获授权后，全部版本恢复使用。")
                    .foregroundStyle(.secondary)
                HStack {
                    Button("确认仍获授权") {
                        maintain("正在确认…", done: "已确认「\(item.name)」仍获授权。") {
                            try VoiceVault.shared.confirmPermission(item.id)
                        }
                    }
                    Button("撤销授权…", role: .destructive) { revoking = item }
                }
            } else if item.revokedAt == nil, !studio.health.ledgerLost {
                Text("缺少 \(item.missing.joined(separator: "、"))")
                Button("重连声音包…") { inspect(item.id) }
                Button("撤销授权…", role: .destructive) { revoking = item }
            }
            if item.revokedAt != nil {
                Text("授权已撤销，不能再用于合成。原始录音、参考音和授权材料仍保存在本机，可以单独删除。")
                    .foregroundStyle(.secondary)
            }
            Button("删除本机保存的录音与授权材料…", role: .destructive) { erasing = item }
        }
        if studio.model.project != nil {
            Divider()
            share
        }
        Text("声音包是明文 ZIP，包含原始文件、参考音、文字稿和授权材料。仅向许可范围内的接收人分享。")
            .font(.callout).foregroundStyle(.secondary)
            .frame(maxWidth: .infinity, alignment: studio.mine.isEmpty ? .center : .leading)
            .alert("撤销相关声音的使用许可？", isPresented: presence($revoking), presenting: revoking) { item in
                Button("撤销并删除本机材料", role: .destructive) { revoke(item, erasing: true) }
                Button("仅撤销，保留材料", role: .destructive) { revoke(item, erasing: false) }
                Button("取消", role: .cancel) {}
            } message: { item in
                Text("本机将永久停用「\(item.name)」的全部版本和相同录音的关联声音，之后重新导入也不能恢复。\(usage(item))\n“仅撤销”时，录音与授权材料仍保存在本机。已有成品和已分享的副本不受影响。")
            }
            .alert("删除本机保存的录音与授权材料？", isPresented: presence($erasing), presenting: erasing) { item in
                Button("删除", role: .destructive) { erase(item) }
                Button("取消", role: .cancel) {}
            } message: { item in
                Text(item.revokedAt != nil
                     ? "将删除「\(item.name)」及已一并撤销的关联声音的原件、参考音、授权材料和文字稿，无法恢复。撤销记录会保留，防止重新导入后再次启用。\(usage(item))"
                     : "将删除「\(item.name)」全部版本的原件、参考音、授权材料和文字稿，无法恢复。这不等于撤销授权，持有声音包的人仍可重新导入。\(usage(item))")
            }
            .alert("核对声音授权", isPresented: presence($importing), presenting: importing) { item in
                Button("已核对并获准使用") { receive(item) }
                Button("取消", role: .cancel) {}
            } message: { item in
                Text("\(item.name) · 第 \(item.revision) 版\n\(item.source)\n\(description(item))\n\(item.transcript.prefix(160))\n请向提供者核实使用范围，文件摘要无法证明授权人身份。")
            }
    }

    private func unconfirmed(_ item: VoiceRecord) -> Bool { studio.health.unconfirmed.contains(item.id) }

    private func presence(_ value: Binding<VoiceRecord?>) -> Binding<Bool> {
        Binding(get: { value.wrappedValue != nil }, set: { if !$0 { value.wrappedValue = nil } })
    }

    /// 声音库的损坏提示与恢复入口。
    @ViewBuilder private var notices: some View {
        if studio.health.ledgerLost {
            VStack(alignment: .leading, spacing: 6) {
                Label("撤销记录已损坏，克隆和导入已暂停", systemImage: "exclamationmark.triangle").foregroundStyle(.red)
                Text("无法确认哪些声音撤销过授权。如有系统备份，请先恢复声音库目录里的 revocations.json。旧备份里没有备份之后的撤销，所以恢复后，无法判断的声音要由你逐个重新确认才能使用。也可以重建记录：现有声音会全部视为已撤销，之后可以保存新的声音。")
                    .foregroundStyle(.secondary)
                Button("重建撤销记录…", role: .destructive) { rebuilding = true }
            }
            .alert("重建撤销记录？", isPresented: $rebuilding) {
                Button("停用现有声音并重建", role: .destructive) {
                    maintain("正在重建撤销记录…") { try VoiceVault.shared.rebuildRevocations() }
                }
                Button("取消", role: .cancel) {}
            } message: { Text("声音库中现有的 \(studio.mine.count) 个版本将永久停用，相同录音也不能再次保存。此操作无法撤销。") }
        }
        if !studio.health.unconfirmed.isEmpty {
            VStack(alignment: .leading, spacing: 6) {
                Label("撤销记录已从备份恢复，以下声音需要重新确认授权", systemImage: "exclamationmark.triangle")
                    .foregroundStyle(.orange)
                Text(studio.records.filter(unconfirmed).map { "\($0.name) 第 \($0.revision) 版" }.joined(separator: "、"))
                    .textSelection(.enabled)
                Text("备份之后撤销过的声音，备份里没有记录。请逐个选中，确认仍获授权或重新撤销；在此之前它们不能用于合成。")
                    .foregroundStyle(.secondary)
            }
        }
        if studio.health.recovered || studio.health.dropped > 0 {
            Label(studio.health.dropped > 0
                  ? "声音库索引曾损坏，有 \(studio.health.dropped) 条读不出，其余声音不受影响。可重新导入对应的声音包。"
                  : "声音库索引曾损坏，已从备份恢复。", systemImage: "exclamationmark.triangle")
                .foregroundStyle(.orange)
        }
        if studio.health.unlisted > 0 {
            HStack {
                Text("本机还有 \(studio.health.unlisted) 个不属于任何声音的录音或材料文件。").foregroundStyle(.secondary)
                Button("清除…", role: .destructive) { clearing = true }
            }
            .alert("清除这些文件？", isPresented: $clearing) {
                Button("清除", role: .destructive) {
                    maintain("正在清除…") { try VoiceVault.shared.eraseUnlisted() }
                }
                Button("取消", role: .cancel) {}
            } message: { Text("删除后，索引中读不出的声音只能通过声音包重新导入。") }
        }
    }

    /// 声音正被引用时说明后果。只能看到当前打开的项目。
    private func usage(_ item: VoiceRecord) -> String {
        let group = item.id.split(separator: ":").dropFirst().first
        let used = studio.referenced.contains { $0.split(separator: ":").dropFirst().first == group }
        return used ? "\n当前项目正在使用这个声音：尚未合成的句子会失败，需要改用其他声音；已合成的成品保留。"
            : "\n其他项目如果用了它，未合成的句子需要改用其他声音。"
    }

    private func revoke(_ item: VoiceRecord, erasing: Bool) {
        maintain("撤销中…", done: erasing ? "已撤销授权，并删除本机保存的录音与授权材料。"
                 : "已撤销授权。录音与授权材料仍保存在本机，可在这里单独删除。") {
            try VoiceVault.shared.revoke(item.id, erasing: erasing)
        }
    }

    private func erase(_ item: VoiceRecord) {
        maintain("正在删除…", done: "已删除本机保存的录音与授权材料。") { try VoiceVault.shared.erase(item.id) }
    }

    /// 改动声音库后重启渲染，停下仍在用旧声音的合成。中途出错也要刷新，撤销可能已经生效。
    private func maintain(_ title: String, done: String? = nil, _ change: @escaping @Sendable () throws -> Void) {
        studio.run(title, cancellable: false) {
            let result = await Task.detached { Result { try change() } }.value
            // 结束排队中的本机合成，释放已缓存的参考条件。
            if let renderer = studio.model.renderer { _ = await renderer.restart() }
            _ = try? await studio.model.client?.unloadIdleWorkers()
            carried.removeAll()
            try await studio.refresh()
            try result.get()
            studio.message = done
        }
    }

    private func description(_ item: VoiceRecord) -> String {
        switch item.consent {
        case let .authorized(owner, license, proof): "授权人 \(owner) · \(license) · 证明 \(proof.count) 字节"
        case let .recorded(statement, recognized, _): "本人声明 \(statement) · 转写 \(recognized)"
        case let .designed(prompt, model): "设计模型 \(model) · \(prompt)"
        }
    }

    private func inspect(_ expected: String? = nil) {
        guard let url = studio.pickFile([UTType(filenameExtension: "awvoice") ?? .data]) else { return }
        studio.run("正在检查声音包…") {
            let record = try await Task.detached { try VoiceVault.shared.inspect(url) }.value
            guard expected == nil || record.id == expected else { throw VoiceVaultError.conflict }
            reconnect = expected
            importURL = url
            importing = record
        }
    }

    private func receive(_ record: VoiceRecord) {
        guard let url = importURL else { return }
        let expected = reconnect
        studio.run("正在导入…", cancellable: false) {
            let saved = try await Task.detached {
                if let expected { return try VoiceVault.shared.relink(expected, from: url, confirming: record) }
                return try VoiceVault.shared.importVoice(url, confirming: record)
            }.value
            studio.selected = saved.id
            try await studio.refresh()
        }
    }

    private func export(_ record: VoiceRecord) {
        let panel = NSSavePanel()
        panel.nameFieldStringValue = "声音-\(record.fingerprint.prefix(10)).awvoice"
        panel.message = "将保存明文原件、样音和授权资料，请确认许可允许分享。"
        guard panel.runModal() == .OK, let url = panel.url else { return }
        studio.run("正在打包…", cancellable: false) {
            try await Task.detached { try VoiceVault.shared.exportVoice(record.id, to: url) }.value
            studio.message = "声音包已导出。"
        }
    }

    @ViewBuilder private var share: some View {
        Text("分享当前项目").font(.headline)
        ForEach(studio.missing, id: \.self) { id in
            HStack {
                Text("本书有不可用的声音 · \(id.suffix(12))")
                Button("查找声音包…") { inspect(id) }
            }
        }
        if !studio.missingBuiltin.isEmpty {
            HStack {
                Text("本书有 \(studio.missingBuiltin.count) 个内置声音还没下载")
                Button("去下载") { studio.section = .builtin }
            }
        }
        Text("副本包含书稿。内置声音不用携带，对方在声音库里就能下载。其余声音的素材默认不携带，接收人可以另行重连。").foregroundStyle(.secondary)
        ForEach(studio.mine.filter { $0.isUsable && studio.referenced.contains($0.id) }) { item in
            Toggle("携带 \(item.name) 第 \(item.revision) 版、原件及授权材料", isOn: Binding(
                get: { carried.contains(item.id) },
                set: { if $0 { carried.insert(item.id) } else { carried.remove(item.id) } }
            ))
        }
        VStack(alignment: .leading, spacing: 6) {
            Text("内置音效自动携带。你自己导入或生成的配乐、环境声和音效，只有勾选后才会随副本带走；没带走的音轨在对方那里会静音，人声照常播放，可在声音库里重连。只附带混音音频，不带原件和分析记录。")
                .font(.callout).foregroundStyle(.secondary)
            if let soundFailure { Text(soundFailure).foregroundStyle(.orange) }
            if !damagedSounds.isEmpty {
                Text("以下素材的文件已损坏或缺失，不会随副本带走，其余照常：\(damagedSounds.joined(separator: "、"))。可先在声音库里修复，再重新分享。")
                    .foregroundStyle(.orange).fixedSize(horizontal: false, vertical: true)
            }
            ForEach(shareableSounds) { item in
                Toggle("携带\(item.typeName)「\(item.name)」 · \(item.license)\(item.credit.map { " · " + $0 } ?? "")", isOn: Binding(
                    get: { carriedSounds.contains(item.id) },
                    set: { if $0 { carriedSounds.insert(item.id) } else { carriedSounds.remove(item.id) } }
                ))
            }
        }
        .task(id: studio.model.project?.url) {
            carriedSounds.removeAll()
            shareableSounds = []
            damagedSounds = []
            soundFailure = nil
            guard let store = studio.model.project else { return }
            let project = store.project, source = store.url
            do {
                let (items, damaged) = try await Task.detached {
                    (try VoiceProjectShare.shareableSounds(in: project, source: source),
                     try SoundShare.damaged(in: source, references: VoiceProjectShare.soundReferences(in: project)))
                }.value
                if !Task.isCancelled { (shareableSounds, damagedSounds) = (items, damaged) }
            } catch {
                if !Task.isCancelled { soundFailure = "无法核对音效素材，本次不携带。" }
            }
        }
        Button("存储分享副本…") {
            guard let store = studio.model.project else { return }
            let panel = NSSavePanel()
            panel.nameFieldStringValue = "有声书分享"
            guard panel.runModal() == .OK, let destination = panel.url else { return }
            let project = store.project, source = store.url, ids = carried, sounds = carriedSounds
            studio.run("正在创建分享副本…", cancellable: false) {
                try await Task.detached {
                    try VoiceProjectShare.export(project: project, source: source, destination: destination,
                                                 selectedVoiceIDs: ids, selectedSoundIDs: sounds)
                }.value
                carried.removeAll()
                carriedSounds.removeAll()
                studio.message = "分享副本已保存，仅携带勾选且快照中仍在使用的素材。"
            }
        }
    }
}
