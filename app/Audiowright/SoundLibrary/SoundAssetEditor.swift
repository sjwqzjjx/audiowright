// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 导入和编辑共用的说明字段。
struct SoundDetails {
    var name = ""
    var tags = ""
    var license = ""
    var credit = ""
    var shareable = false

    init() {}

    init(_ asset: SoundAsset) {
        name = asset.name
        tags = asset.tags.joined(separator: "，")
        license = asset.license
        credit = asset.credit ?? ""
        shareable = asset.shareable
    }

    /// 标签允许含斜杠和空格，只按逗号、顿号和分号分开。
    var tagList: [String] {
        tags.split(whereSeparator: { ",，、;；\n".contains($0) })
            .map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
    }

    var isComplete: Bool {
        ![name, license].contains { $0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
    }
}

struct SoundDetailFields: View {
    @Binding var details: SoundDetails

    var body: some View {
        TextField("名称", text: $details.name)
        TextField("标签", text: $details.tags, prompt: Text("用逗号或顿号分隔"))
        TextField("许可", text: $details.license, prompt: Text("例如 CC BY 4.0，可附网址"))
        TextField("作者或来源", text: $details.credit, prompt: Text("可选，署名许可需要"))
        Toggle("我有权随项目再分发此音频", isOn: $details.shareable)
    }
}

struct SoundEditSheet: View {
    let asset: SoundAsset
    let root: URL
    @Environment(\.dismiss) private var dismiss
    @State private var details: SoundDetails
    @State private var working = false
    @State private var failure: String?

    init(asset: SoundAsset, root: URL) {
        self.asset = asset
        self.root = root
        _details = State(initialValue: SoundDetails(asset))
    }

    var body: some View {
        Form {
            Text("编辑素材信息").font(.headline)
            SoundDetailFields(details: $details)
            Text("只改说明，不影响已经插入的音轨。").font(.caption).foregroundStyle(.secondary)
            if let failure { Text(failure).foregroundStyle(.red) }
            HStack {
                Button("取消") { dismiss() }.keyboardShortcut(.cancelAction)
                Button("保存", action: save).keyboardShortcut(.defaultAction).disabled(!details.isComplete)
            }
        }
        .disabled(working).padding(20).frame(width: 400)
    }

    private func save() {
        working = true
        Task {
            do {
                _ = try await SoundLibrary.shared.update(
                    asset, projectURL: root, name: details.name, tags: details.tagList, license: details.license,
                    credit: details.credit, shareable: details.shareable)
                dismiss()
            } catch { failure = error.localizedDescription; working = false }
        }
    }
}

/// 删除前要说明的影响。
struct SoundUsage: Identifiable, Sendable {
    let asset: SoundAsset
    let tracks: Int
    let chapters: [String]
    var id: String { asset.id }

    static func read(_ asset: SoundAsset, library: [SoundAsset], project: Project) throws -> SoundUsage {
        // 另有同样音频的素材时，删掉这一条不影响音轨。
        guard !library.contains(where: { $0.id != asset.id && $0.fingerprint == asset.fingerprint }) else {
            return SoundUsage(asset: asset, tracks: 0, chapters: [])
        }
        var tracks = 0, chapters: [String] = []
        for chapter in try project.chapters() {
            let used = try project.mixClips(chapterId: chapter.id)
                .filter { $0.settings.fingerprint == asset.fingerprint }.count
            if used > 0 { tracks += used; chapters.append(chapter.displayTitle) }
        }
        return SoundUsage(asset: asset, tracks: tracks, chapters: chapters)
    }

    var message: String {
        guard tracks > 0 else { return "没有音轨在使用它。项目里保存的音频和原件会一并删除，不能撤销。" }
        let names = chapters.prefix(3).joined(separator: "、") + (chapters.count > 3 ? "等 \(chapters.count) 章" : "")
        return "\(names)的 \(tracks) 条音轨正在使用它。删除后这些音轨会静音，导出前需要替换或移除。项目里保存的音频和原件会一并删除，不能撤销。"
    }
}
