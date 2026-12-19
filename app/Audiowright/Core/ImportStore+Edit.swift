// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

/// 预览树的编辑：合并、拆分、设卷 / 章、朗读勾选、重命名。失败时 editError 给中文原因，预览不变。
extension ImportStore {
    func merge(_ id: UInt32) async {
        await edit { try $0.mergeIntoPrevious(nodeId: id) }
    }

    func split(_ id: UInt32, atParagraph index: UInt32, title: String) async {
        await edit { try $0.splitAt(nodeId: id, paragraphIndex: index, newTitle: title) }
    }

    /// 卷 ↔ 章
    func toggleKind(_ id: UInt32) async {
        guard let node = preview?.nodes.first(where: { $0.id == id }) else { return }
        let kind: ImportNodeKind = node.kind == .volume ? .chapter : .volume
        await edit { try $0.setKind(nodeId: id, kind: kind) }
    }

    func setNarrate(_ ids: [UInt32], _ on: Bool) async {
        await edit { session in
            var last = session.preview()
            for id in ids { last = try session.setNarrate(nodeId: id, narrate: on) }
            return last
        }
    }

    func rename(_ id: UInt32, _ title: String) async {
        await edit { try $0.rename(nodeId: id, title: title) }
    }

    /// 某章的段落（拆分时让用户点选从哪一段开始），最多取 2 万字。
    func paragraphs(of id: UInt32) async -> [String] {
        guard let session else { return [] }
        let text = try? await Task.detached { try session.chapterExcerpt(nodeId: id, maxChars: 20_000) }.value
        return text?.components(separatedBy: "\n") ?? []
    }

    private func edit(_ change: @escaping @Sendable (ImportSession) throws -> ImportPreview) async {
        guard let session else { return }
        do {
            let next = try await Task.detached { try change(session) }.value
            preview = next
            editError = nil
            if let selected = selectedNodeID, !next.nodes.contains(where: { $0.id == selected }) {
                selectedNodeID = nil
            }
        } catch {
            editError = CoreErrorText.message(error)
        }
    }
}
