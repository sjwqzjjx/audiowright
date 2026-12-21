// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// M2 验收 §10.4（只在 AW_ACCEPTANCE=1 时跑，用 scripts/m2-acceptance.sh）：自制的 Markdown、MOBI、AZW3、PDF，
// 中英文各一份（封面、版权页、目录、正文、后记），经导入向导（ImportStore）打开并建项目：
// 朗读的章正好是正文章，前置 / 后置页都是“默认不朗读”，正文第一章没被误判；
// 扫描版 PDF 与带 DRM 的 MOBI 给中文提示。MOBI / AZW3 由 core/aw-import/tests/m2_acceptance.rs 现场生成。

import AWCore
import XCTest
@testable import Audiowright

@MainActor
final class M2ImportAcceptanceTests: XCTestCase {
    private var tmp: TempDir!

    override func setUp() async throws { tmp = try TempDir("aw-m2-import-acceptance") }
    override func tearDown() async throws { tmp = nil }

    private static var repoRoot: URL {
        URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
    }

    /// Rust 生成的样本目录：AW_ACCEPTANCE_OUT/import-samples。
    private func samplesDirectory() throws -> URL {
        let env = ProcessInfo.processInfo.environment["AW_ACCEPTANCE_OUT"].flatMap { $0.isEmpty ? nil : $0 }
        guard let env else { throw M2AcceptanceFailure("没有 AW_ACCEPTANCE_OUT，找不到 Rust 生成的 MOBI / AZW3 样本") }
        return URL(fileURLWithPath: env, isDirectory: true).appendingPathComponent("import-samples", isDirectory: true)
    }

    // MARK: - 样本

    static let enMarkdown = """
    # The Lighthouse Keeper

    ![cover](cover.jpg)

    ## Copyright

    Copyright © 2026 Mara Vale. All rights reserved.

    ISBN 978-0-00-000000-0

    ## Contents

    - [Chapter 1: Fog](#c1)
    - [Chapter 2: Harbour](#c2)
    - [Afterword](#after)

    ## Chapter 1: Fog

    The fog rolled in from the sea and the lamp turned slowly. “The fog is thicker than ever tonight,” said Joe.

    ## Chapter 2: Harbour

    At dawn the boats came into the harbour one by one. “The boats are back!” Lan cried.

    ## Afterword

    I lived by the sea for a year while writing this book.

    """

    static let zhPdfPages: [[String]] = [
        ["灯塔守夜人", "沈远舟 著"],
        ["版权信息", "ISBN 978-7-0000-1111-2", "版权所有 侵权必究", "定价：38.00元"],
        ["目录", "第一章 起雾 ........ 1", "第二章 回港 ........ 3", "后记 ........ 5"],
        ["第一章 起雾", "海面上起了雾，灯塔的光一圈一圈扫过去。", "“今晚的雾比往年都大。”老周说。", "1"],
        ["灯塔守夜人", "雾一直没有散。", "2"],
        ["第二章 回港", "天亮以后，渔船一条一条地靠了岸。", "“船回来了！”阿岚喊道。", "3"],
        ["灯塔守夜人", "码头上热闹起来。", "4"],
        ["后记", "写这本书的时候，我在海边住了一年。", "5"],
    ]
    static let zhPdfOutline: [(String, Int)] = [
        ("封面", 0), ("版权信息", 1), ("目录", 2), ("第一章 起雾", 3), ("第二章 回港", 5), ("后记", 7),
    ]

    /// 英文 PDF 不带书签：靠标题行切章；目录页里的“Chapter 1 …… 1”不能被当成正文第一章。
    static let enPdfPages: [[String]] = [
        ["The Lighthouse Keeper", "Mara Vale"],
        ["Copyright © 2026 Mara Vale. All rights reserved.", "ISBN 978-0-00-000000-0"],
        ["Contents", "Chapter 1 ........ 1", "Chapter 2 ........ 2", "Afterword ........ 3"],
        ["Chapter 1", "The fog rolled in from the sea and the lamp turned", "slowly. “The fog is thicker than ever tonight,” said Joe.", "1"],
        ["Chapter 2", "At dawn the boats came into the harbour one by one.", "“The boats are back!” Lan cried.", "2"],
        ["Afterword", "I lived by the sea for a year while writing this book.", "3"],
    ]

    // MARK: - 测试

    func testImportFormatsSkipFrontAndBackMatter() async throws {
        guard ProcessInfo.processInfo.environment["AW_ACCEPTANCE"] == "1" else {
            throw XCTSkip("M2 验收只在 AW_ACCEPTANCE=1 时跑（scripts/m2-acceptance.sh）")
        }
        let samples = try samplesDirectory()
        let zhMd = Self.repoRoot.appendingPathComponent("core/aw-import/tests/fixtures/md/zh.md")
        let enMd = try tmp.write(Self.enMarkdown, name: "lighthouse.md")
        let zhPdf = tmp.url.appendingPathComponent("灯塔守夜人.pdf")
        try TestPdf.make(at: zhPdf, pages: Self.zhPdfPages, outline: Self.zhPdfOutline, title: "灯塔守夜人", author: "沈远舟")
        let enPdf = tmp.url.appendingPathComponent("lighthouse.pdf")
        try TestPdf.make(at: enPdf, pages: Self.enPdfPages)

        let zhBody = ["第一章 起雾", "第二章 回港"]
        let enBody = ["Chapter 1: Fog", "Chapter 2: Harbour"]
        let cases: [(String, URL, [String])] = [
            ("Markdown 中文", zhMd, ["第一章 风起", "第二章 云涌"]),
            ("Markdown 英文", enMd, enBody),
            ("MOBI 中文", samples.appendingPathComponent("zh.mobi"), zhBody),
            ("MOBI 英文", samples.appendingPathComponent("en.mobi"), enBody),
            ("AZW3 中文", samples.appendingPathComponent("zh.azw3"), zhBody),
            ("AZW3 英文", samples.appendingPathComponent("en.azw3"), enBody),
            ("PDF 中文", zhPdf, zhBody),
            ("PDF 英文", enPdf, ["Chapter 1", "Chapter 2"]),
        ]
        var passed = 0
        for (label, url, body) in cases where try await checkImport(label, url: url, body: body) { passed += 1 }

        let scanned = tmp.url.appendingPathComponent("扫描件.pdf")
        try TestPdf.make(at: scanned, pages: [["x"], ["x"]], textLayer: false)
        let scannedMessage = try await failureMessage(scanned)
        XCTAssertEqual(scannedMessage, "这个 PDF 没有文字层（可能是扫描件），暂不支持")
        let drmMessage = try await failureMessage(samples.appendingPathComponent("drm.mobi"))
        XCTAssertTrue(drmMessage.contains("DRM"), drmMessage)
        print("M2-IMPORT 扫描版 PDF：\(scannedMessage)")
        print("M2-IMPORT 带 DRM 的 MOBI：\(drmMessage)")
        print("M2-METRIC import 通过 \(passed)/\(cases.count) 个样本，扫描版 PDF 与 DRM MOBI 均给出中文提示")
    }

    /// 打开、检查预览、建项目、再从项目里读一遍章节。全部符合时返回 true。
    private func checkImport(_ label: String, url: URL, body: [String]) async throws -> Bool {
        let store = ImportStore(projectsDirectory: tmp.url.appendingPathComponent("projects"))
        await store.open(url)
        guard store.phase == .ready else {
            XCTFail("\(label)：打开失败 \(store.phase)")
            return false
        }
        let chapters = store.chapters
        let listing = chapters.map { "\($0.title)[\($0.narrate ? "朗读" : "不朗读")·\($0.chapterKind)]" }
        print("M2-IMPORT \(label)（\(url.lastPathComponent)）：\(listing.joined(separator: "、"))")
        let before = failureCount
        XCTAssertEqual(store.narratedChapters.map(\.title), body, "\(label)：朗读的章应正好是正文章")
        XCTAssertEqual(store.narratedChapters.first?.title, body.first, "\(label)：正文第一章")
        for c in chapters where !c.narrate {
            XCTAssertNotEqual(c.chapterKind, .body, "\(label)：\(c.title) 不朗读却标成正文")
        }
        XCTAssertTrue(chapters.contains { !$0.narrate && $0.chapterKind == .front }, "\(label)：应有前置页")
        XCTAssertTrue(chapters.contains { !$0.narrate && $0.chapterKind == .back }, "\(label)：后记应标为后置页")

        let made = await store.create()
        guard let summary = made else {
            XCTFail("\(label)：建项目失败 \(store.phase)")
            return false
        }
        let project = try Project.open(path: summary.path)
        let saved = try project.chapters()
        XCTAssertEqual(saved.filter(\.narrate).map(\.title), body, "\(label)：项目里朗读的章")
        XCTAssertTrue(saved.filter { !$0.narrate }.allSatisfy { $0.kind != .body }, "\(label)：项目里不朗读的章都不是正文")
        return failureCount == before
    }

    private var failureCount: Int { testRun?.failureCount ?? 0 }

    private func failureMessage(_ url: URL) async throws -> String {
        let store = ImportStore(projectsDirectory: tmp.url)
        await store.open(url)
        guard case .failed(let message) = store.phase else {
            XCTFail("\(url.lastPathComponent) 应导入失败：\(store.phase)")
            return ""
        }
        return message
    }
}

/// 验收前置条件不满足（算失败，不能 XCTSkip：脚本会把跳过当成假通过）。
struct M2AcceptanceFailure: LocalizedError {
    let message: String
    init(_ message: String) { self.message = message }
    var errorDescription: String? { message }
}
