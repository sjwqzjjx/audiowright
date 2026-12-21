// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation
import PDFKit

/// PDFKit 抽出的内容：每页文字、书签（先序）、标题作者。交给 Rust 的 `ImportSession.importPdfExtracted` 组装。
struct PdfExtraction: Sendable {
    let pages: [String]
    let outline: [PdfOutlineEntry]
    let meta: PdfMeta
}

/// 用系统 PDFKit 抽取 PDF（中日韩文字的抽取质量和排版顺序好于纯 Rust 方案，且无需打包）。
/// 同步执行，请在后台线程调用。错误用 AWCore 的 `ImportError`，界面统一经 `CoreErrorText` 显示。
enum PdfExtractor {
    /// 书签最多读这么深（更深的并进上一级章，和 EPUB 一样）。
    static let maxOutlineDepth = 8

    static func extract(url: URL) throws -> PdfExtraction {
        guard let doc = PDFDocument(url: url) else {
            throw ImportError.Corrupt(message: "无法打开这个 PDF（文件可能已损坏）")
        }
        if doc.isLocked && !doc.unlock(withPassword: "") {
            throw ImportError.Protected(message: "这个 PDF 有密码保护，无法导入")
        }
        // 每页的临时对象及时释放，上千页的 PDF 峰值内存不随页数累积。
        let pages = (0..<doc.pageCount).map { i in autoreleasepool { doc.page(at: i)?.string ?? "" } }
        var outline: [PdfOutlineEntry] = []
        if let root = doc.outlineRoot { collect(root, depth: 0, doc: doc, into: &outline) }
        let attrs = doc.documentAttributes ?? [:]
        let meta = PdfMeta(title: text(attrs[PDFDocumentAttribute.titleAttribute]),
                           author: text(attrs[PDFDocumentAttribute.authorAttribute]))
        return PdfExtraction(pages: pages, outline: outline, meta: meta)
    }

    /// 先序遍历书签。没有目的页的书签跳过（它的子书签照常收）。
    private static func collect(_ node: PDFOutline, depth: Int, doc: PDFDocument, into out: inout [PdfOutlineEntry]) {
        guard depth < maxOutlineDepth else { return }
        for i in 0..<node.numberOfChildren {
            guard let child = node.child(at: i) else { continue }
            let label = (child.label ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            if let page = child.destination?.page, !label.isEmpty {
                let index = doc.index(for: page)
                if index != NSNotFound, index >= 0 {
                    out.append(PdfOutlineEntry(title: label, pageIndex: UInt32(index), depth: UInt32(depth)))
                }
            }
            collect(child, depth: depth + 1, doc: doc, into: &out)
        }
    }

    private static func text(_ value: Any?) -> String? {
        guard let s = (value as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !s.isEmpty else { return nil }
        return s
    }
}
