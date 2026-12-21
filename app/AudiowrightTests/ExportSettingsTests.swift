// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// 导出设置（M2 §11-3、§11-4）：默认取导入元数据、按书保存、响度预设、元数据与封面写进 M4B
// （用 AVFoundation 读回核对）、cue 表与章节一致。真 Rust 核心 + 假引擎。

import AppKit
import AVFoundation
import AWCore
import AWInferenceProtocol
import XCTest
@testable import Audiowright

@MainActor
final class ExportSettingsTests: XCTestCase {
    private var tmp: TempDir!
    private var controller: RenderController?

    override func setUp() async throws { tmp = try TempDir("aw-export-settings") }

    override func tearDown() async throws {
        await controller?.shutdown()
        controller = nil
        tmp = nil
    }

    private var outDir: URL { tmp.url.appendingPathComponent("out", isDirectory: true) }

    private func open() async throws -> ProjectStore {
        try await ProjectStore.open(url: try await tmp.createProject(TestBooks.big(chapters: 2, sentences: 3)))
    }

    private func render(_ store: ProjectStore) async throws {
        let c = RenderController(store: store, engine: FakeEngine(),
                                 profile: RenderProfile(modelID: .qwen3CustomVoice0_6B, lanes: 2))
        controller = c
        _ = await c.start()
        await c.enqueueBook()
        try await waitUntil("全书合成完", timeout: 60) {
            Task { await store.refreshAllStatuses() }
            return store.bookStatus.map { $0.ready == $0.total && $0.total > 0 } ?? false
        }
    }

    private func waitDone(_ e: ExportController) async throws {
        try await waitUntil("导出结束", timeout: 60) {
            if case .running = e.phase { return false }
            return true
        }
    }

    /// 一张 8×8 的 PNG。
    private func writePNG() throws -> URL {
        let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: 8, pixelsHigh: 8, bitsPerSample: 8,
                                   samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                                   colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0)!
        let data = try XCTUnwrap(rep.representation(using: .png, properties: [:]))
        let url = tmp.url.appendingPathComponent("封面.png")
        try data.write(to: url)
        return url
    }

    func testDefaultsComeFromImportedBook() async throws {
        let store = try await open()
        let e = ExportController(store: store, directory: outDir)
        XCTAssertEqual(e.settings.loudness, .standard)
        XCTAssertEqual(e.settings.metadata.title, store.summary.title)
        XCTAssertEqual(e.settings.metadata.narrator, "")
        XCTAssertEqual(e.settings.cover, .noCover)
        XCTAssertNil(e.coverPreviewPath)
        XCTAssertEqual(ExportController.loudnessPresets.map(\.title), ["标准", "ACX", "播客"])
    }

    func testEmptyTitleFailsBeforeExport() async throws {
        let store = try await open()
        let e = ExportController(store: store, directory: outDir)
        e.settings.metadata.title = "   "
        e.start()
        guard case .failed(let failure) = e.phase else { return XCTFail("应报错：\(e.phase)") }
        XCTAssertTrue(failure.message.contains("书名"), failure.message)
    }

    func testMetadataCoverAndCueAreWrittenAndSettingsPersist() async throws {
        let store = try await open()
        try await render(store)
        let e = ExportController(store: store, directory: outDir)
        let png = try writePNG()
        let pngData = try Data(contentsOf: png)
        e.chooseCover(url: png)
        XCTAssertEqual(e.settings.cover, .custom)
        XCTAssertNotNil(e.coverPreviewPath)
        e.settings.loudness = .podcast
        e.settings.metadata = ExportMetadata(title: "改过的书名", author: "作者甲", narrator: "朗读者乙",
                                             year: "2026", genre: "武侠", description: "一段简介。")
        e.start()
        try await waitDone(e)
        guard case .finished(let files) = e.phase else { return XCTFail("应导出成功：\(e.phase)") }
        let file = try XCTUnwrap(files.first)

        let asset = AVURLAsset(url: URL(fileURLWithPath: file.path))
        let items = try await asset.load(.metadata)
        func text(_ key: String) async throws -> String? {
            guard let item = items.first(where: { $0.identifier?.rawValue == "itsk/\(key)" }) else { return nil }
            return try await item.load(.stringValue)
        }
        let nam = try await text("%A9nam")
        let art = try await text("%A9ART")
        let wrt = try await text("%A9wrt")
        let day = try await text("%A9day")
        let gen = try await text("%A9gen")
        let desc = try await text("desc")
        XCTAssertEqual(nam, "改过的书名")
        XCTAssertEqual(art, "作者甲")
        XCTAssertEqual(wrt, "朗读者乙")
        XCTAssertEqual(day, "2026")
        XCTAssertEqual(gen, "武侠")
        XCTAssertEqual(desc, "一段简介。")
        let cover = try XCTUnwrap(items.first { $0.identifier == .iTunesMetadataCoverArt })
        let coverData = try await cover.load(.dataValue)
        XCTAssertEqual(coverData, pngData)

        let cuePath = try XCTUnwrap(file.cuePath)
        let cue = try String(contentsOfFile: cuePath, encoding: .utf8)
        let expected = file.chapters.map { c -> String in
            let s = c.startMs / 1000
            return String(format: "%02d:%02d:%02d", s / 3600, s / 60 % 60, s % 60) + "\t\(c.title)\n"
        }.joined()
        XCTAssertEqual(cue, expected)
        XCTAssertEqual(file.chapters.count, 2)

        // 按书保存：重新打开面板读到的是刚才的设置
        let again = ExportController(store: store, directory: outDir)
        XCTAssertEqual(again.settings.loudness, .podcast)
        XCTAssertEqual(again.settings.metadata.narrator, "朗读者乙")
        XCTAssertEqual(again.settings.cover, .custom)
    }

    /// 审查 M9：没点导出就关面板，合法的改动也要保存；不合法的（如书名清空）不保存，也不覆盖上次的设置。
    func testDraftIsSavedWhenSheetCloses() async throws {
        let store = try await open()
        let e = ExportController(store: store, directory: outDir)
        e.settings.loudness = .acx
        e.settings.metadata.narrator = "朗读者丙"
        e.saveDraft()
        let again = ExportController(store: store, directory: outDir)
        XCTAssertEqual(again.settings.loudness, .acx)
        XCTAssertEqual(again.settings.metadata.narrator, "朗读者丙")

        again.settings.metadata.title = ""
        again.settings.loudness = .podcast
        again.saveDraft()
        XCTAssertEqual(ExportController(store: store, directory: outDir).settings.loudness, .acx)
    }

    /// 审查 M9：封面来源和预览路径缓存下来，选图后立刻更新。
    func testCoverChoicesRefreshAfterChoosingImage() async throws {
        let store = try await open()
        let e = ExportController(store: store, directory: outDir)
        XCTAssertEqual(e.coverChoices, [.noCover])
        e.chooseCover(url: try writePNG())
        XCTAssertEqual(e.coverChoices, [.custom, .noCover])
        XCTAssertNotNil(e.coverPreviewPath)
        e.settings.cover = .noCover
        XCTAssertNil(e.coverPreviewPath)
    }

    /// 审查 M8：非标准预设说明里讲清楚试听按标准响度播放。
    func testPresetNotesMentionPreviewLoudness() {
        XCTAssertTrue(LoudnessPreset.acx.note.contains("试听"))
        XCTAssertTrue(LoudnessPreset.podcast.note.contains("试听"))
    }
}
