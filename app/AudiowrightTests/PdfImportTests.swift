// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AppKit
import AWCore
import UniformTypeIdentifiers
import XCTest
@testable import Audiowright

/// 测试里现场画 PDF：CoreText 逐行写字，CoreGraphics 写书签和标题作者。文字是自制的。
/// （PDFKit 的 `PDFDocument.write` 在当前系统上会丢掉书签，所以不用它生成样本。）
enum TestPdf {
    static let mediaBox = CGRect(x: 0, y: 0, width: 420, height: 595)

    static func make(at url: URL, pages: [[String]], outline: [(String, Int)] = [],
                     title: String? = nil, author: String? = nil, textLayer: Bool = true) throws {
        var info: [CFString: Any] = [:]
        if let title { info[kCGPDFContextTitle] = title }
        if let author { info[kCGPDFContextAuthor] = author }
        var box = mediaBox
        guard let ctx = CGContext(url as CFURL, mediaBox: &box, info as CFDictionary) else {
            throw XCTSkip("无法创建 PDF 上下文")
        }
        let font = NSFont(name: "PingFang SC", size: 12) ?? NSFont.systemFont(ofSize: 12)
        for lines in pages {
            ctx.beginPDFPage(nil)
            if textLayer {
                var y = mediaBox.height - 50
                for line in lines {
                    let ctLine = CTLineCreateWithAttributedString(NSAttributedString(string: line, attributes: [.font: font]))
                    ctx.textPosition = CGPoint(x: 40, y: y)
                    CTLineDraw(ctLine, ctx)
                    y -= 22
                }
            } else {
                ctx.setFillColor(gray: 0.3, alpha: 1)
                ctx.fill(CGRect(x: 40, y: 200, width: 300, height: 300))
            }
            ctx.endPDFPage()
        }
        if !outline.isEmpty {
            // Destination 是从 1 开始的页号。
            let children: [[String: Any]] = outline.map { ["Title": $0.0, "Destination": $0.1 + 1] }
            CGPDFContextSetOutline(ctx, ["Children": children] as CFDictionary)
        }
        ctx.closePDF()
    }

    /// 中文样本：书名页、版权页、两章（页眉“山海旧事”、页码）、后记，带书签。
    static let zhPages: [[String]] = [
        ["山海旧事", "林知远 著"],
        ["ISBN 978-7-0000-0000-0", "版权所有 侵权必究"],
        ["第一章 风起", "风从山那边吹过来，小镇醒了。", "1"],
        ["山海旧事", "阿青站在码头上。", "2"],
        ["第二章 云涌", "云压得很低。", "3"],
        ["山海旧事", "雨落下来。", "4"],
        ["后记", "这本书写了三年。", "5"],
    ]
    static let zhOutline: [(String, Int)] = [("版权信息", 1), ("第一章 风起", 2), ("第二章 云涌", 4), ("后记", 6)]

    /// 英文样本：没有书签，靠标题行切章；含连字符断词。
    static let enPages: [[String]] = [
        ["The Quiet River", "Ada North"],
        ["Copyright 2026 Ada North. All rights reserved."],
        ["Chapter 1", "The water was slow that summer, and the long reeds",
         "leaned toward it as if they were listening to some-", "thing far away.", "1"],
        ["Chapter 2", "They crossed at dawn.", "2"],
        ["Afterword", "This book took three years.", "3"],
    ]
}

@MainActor
final class PdfImportTests: XCTestCase {
    private var tmp: TempDir!

    override func setUp() async throws { tmp = try TempDir("aw-pdf-import") }
    override func tearDown() async throws { tmp = nil }

    private func zhPdf() throws -> URL {
        let url = tmp.url.appendingPathComponent("山海旧事.pdf")
        try TestPdf.make(at: url, pages: TestPdf.zhPages, outline: TestPdf.zhOutline, title: "山海旧事", author: "林知远")
        return url
    }

    func testExtractorReadsTextOutlineAndMeta() throws {
        let x = try PdfExtractor.extract(url: try zhPdf())
        XCTAssertEqual(x.pages.count, 7)
        XCTAssertTrue(x.pages[2].contains("第一章 风起"), x.pages[2])
        XCTAssertTrue(x.pages[2].contains("风从山那边吹过来"), x.pages[2])
        XCTAssertEqual(x.outline.map(\.title), ["版权信息", "第一章 风起", "第二章 云涌", "后记"])
        XCTAssertEqual(x.outline.map(\.pageIndex), [1, 2, 4, 6])
        XCTAssertEqual(x.outline.map(\.depth), [0, 0, 0, 0])
        XCTAssertEqual(x.meta.title, "山海旧事")
        XCTAssertEqual(x.meta.author, "林知远")
    }

    func testImportStoreOpensChinesePdfWithOutline() async throws {
        let store = ImportStore(projectsDirectory: tmp.url.appendingPathComponent("projects"))
        await store.open(try zhPdf())
        XCTAssertEqual(store.phase, .ready, "\(store.phase)")
        let preview = try XCTUnwrap(store.preview)
        XCTAssertEqual(preview.format, .pdf)
        XCTAssertEqual(preview.title, "山海旧事")
        XCTAssertEqual(store.chapters.map(\.title), ["正文前", "版权信息", "第一章 风起", "第二章 云涌", "后记"])
        XCTAssertEqual(store.chapters.map(\.chapterKind), [.front, .front, .body, .body, .back])
        XCTAssertEqual(store.narratedChapters.map(\.title), ["第一章 风起", "第二章 云涌"])
        let first = try XCTUnwrap(store.chapters.first { $0.title == "第一章 风起" })
        let excerpt = try XCTUnwrap(store.session).chapterExcerpt(nodeId: first.id, maxChars: 200)
        XCTAssertTrue(excerpt.contains("风从山那边吹过来"), excerpt)
        XCTAssertTrue(excerpt.contains("阿青站在码头上"), excerpt)
        XCTAssertFalse(excerpt.contains("山海旧事"), "页眉应去掉：\(excerpt)")
        let created = await store.create()
        XCTAssertNotNil(created, "\(store.phase)")
    }

    func testImportStoreOpensEnglishPdfWithoutOutline() async throws {
        let url = tmp.url.appendingPathComponent("river.pdf")
        try TestPdf.make(at: url, pages: TestPdf.enPages)
        let store = ImportStore(projectsDirectory: tmp.url)
        await store.open(url)
        XCTAssertEqual(store.phase, .ready, "\(store.phase)")
        XCTAssertEqual(store.preview?.title, "river")
        XCTAssertEqual(store.language, "en")
        XCTAssertEqual(store.chapters.map(\.title), ["正文前", "Chapter 1", "Chapter 2", "Afterword"])
        XCTAssertEqual(store.chapters.map(\.chapterKind), [.front, .body, .body, .back])
        let first = try XCTUnwrap(store.chapters.first { $0.title == "Chapter 1" })
        let excerpt = try XCTUnwrap(store.session).chapterExcerpt(nodeId: first.id, maxChars: 500)
        XCTAssertTrue(excerpt.contains("listening to something far away."), excerpt)
    }

    func testScannedPdfShowsChineseMessage() async throws {
        let url = tmp.url.appendingPathComponent("扫描件.pdf")
        try TestPdf.make(at: url, pages: [["x"], ["x"]], textLayer: false)
        let store = ImportStore(projectsDirectory: tmp.url)
        await store.open(url)
        guard case .failed(let message) = store.phase else { return XCTFail("应失败：\(store.phase)") }
        XCTAssertEqual(message, "这个 PDF 没有文字层（可能是扫描件），暂不支持")
    }

    func testBrokenPdfShowsChineseMessage() async throws {
        let store = ImportStore(projectsDirectory: tmp.url)
        await store.open(try tmp.write("%PDF-1.4 不是真的 PDF", name: "坏.pdf"))
        guard case .failed(let message) = store.phase else { return XCTFail("应失败：\(store.phase)") }
        XCTAssertTrue(message.contains("PDF"), message)
    }

    func testImportableTypesCoverNewFormats() {
        let all = ImportableTypes.all
        for ext in ["epub", "txt", "md", "markdown", "mobi", "azw3", "azw", "pdf"] {
            let type = UTType(filenameExtension: ext)
            XCTAssertTrue(all.contains { t in type.map { $0.conforms(to: t) } ?? false }, "缺少 .\(ext)")
        }
    }
}
