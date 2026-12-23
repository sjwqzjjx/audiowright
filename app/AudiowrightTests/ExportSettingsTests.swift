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

    private func render(_ store: ProjectStore, engine: TtsEngine = FakeEngine()) async throws {
        let c = RenderController(store: store, engine: engine,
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

    private static let formats: [(ExportSampleRate, ExportChannels)] = [
        (.hz24000, .mono), (.hz24000, .stereo), (.hz44100, .mono), (.hz44100, .stereo), (.hz48000, .mono), (.hz48000, .stereo),
    ]

    /// 码率列表按编码器在所选采样率和声道下实际支持的码率过滤；每一项都能建出编码器。
    func testBitrateListOnlyHasEncoderSupportedRates() throws {
        for (rate, channels) in Self.formats {
            let hz = Double(rate.hz), ch = Int(channels.count)
            let available = AacEncoder.availableBitratesKbps(sampleRate: hz, channels: ch)
            let list = ExportController.bitrates(sampleRate: rate, channels: channels)
            print("F-METRIC 可用码率 \(rate.title) \(channels.title)：编码器 \(available)，界面 \(list)")
            XCTAssertFalse(list.isEmpty, "\(rate) \(channels)")
            for kbps in list {
                XCTAssertTrue(available.contains(kbps), "\(rate) \(channels) \(kbps)")
                XCTAssertNoThrow(try AacEncoder(sampleRate: hz, channels: ch, bitrateKbps: Int(kbps)), "\(kbps)")
            }
        }
        XCTAssertEqual(ExportController.bitrates(sampleRate: .hz24000, channels: .mono), [48, 64])
        XCTAssertTrue(ExportController.bitrates(sampleRate: .hz48000, channels: .stereo).contains(128))
        // ACX / 播客在 44.1 / 48 kHz 下低码率编码后峰值压不住（实测），只给 ≥ 128 kbps；24 kHz 单声道不受限
        XCTAssertEqual(ExportController.bitrates(sampleRate: .hz48000, channels: .stereo, loudness: .acx),
                       [128, 160, 192, 256])
        XCTAssertEqual(ExportController.bitrates(sampleRate: .hz44100, channels: .mono, loudness: .podcast),
                       [128, 160, 192, 256])
        XCTAssertEqual(ExportController.bitrates(sampleRate: .hz24000, channels: .mono, loudness: .acx), [48, 64])
        // 24 kHz 立体声 48 kbps 编码后响度掉约 1.5 LU（实测），ACX / 播客从 64 kbps 起
        XCTAssertEqual(ExportController.bitrates(sampleRate: .hz24000, channels: .stereo, loudness: .podcast),
                       [64, 96, 128])
        XCTAssertEqual(ExportController.bitrates(sampleRate: .hz24000, channels: .stereo), [48, 64, 96, 128])
    }

    /// 码率按书保存；书上存的码率编码器不支持时回落到最接近的可用值，并给中文提示。
    func testSavedBitratePersistsAndUnsupportedOneFallsBack() async throws {
        let store = try await open()
        let e = ExportController(store: store, directory: outDir)
        XCTAssertEqual(e.bitrate, 64)
        e.bitrate = 48
        e.saveDraft()
        XCTAssertEqual(ExportController(store: store, directory: outDir).bitrate, 48)

        var saved = try store.project.exportSettings()
        saved.bitrateKbps = 128
        _ = try store.project.saveExportSettings(settings: saved)
        let fallback = ExportController(store: store, directory: outDir)
        XCTAssertEqual(fallback.bitrate, 64)
        let notice = try XCTUnwrap(fallback.notice)
        XCTAssertTrue(notice.contains("128 kbps") && notice.contains("64 kbps"), notice)
    }

    /// 换采样率 / 声道后码率列表跟着变；当前码率不再支持时收到最接近的可用值。
    func testChangingFormatRefitsBitrate() async throws {
        let store = try await open()
        let e = ExportController(store: store, directory: outDir)
        e.settings.sampleRate = .hz48000
        e.settings.channels = .stereo
        XCTAssertEqual(e.bitrates, ExportController.bitrates(sampleRate: .hz48000, channels: .stereo))
        e.bitrate = 192
        var mono24 = e.settings
        mono24.sampleRate = .hz24000
        mono24.channels = .mono
        e.settings = mono24
        XCTAssertEqual(e.bitrate, 64)
        XCTAssertTrue(e.notice?.contains("192 kbps") ?? false, e.notice ?? "")
        // 换成 ACX 时 48 kHz 立体声的 64 kbps 不再可选，收到 128
        var stereo48 = e.settings
        stereo48.sampleRate = .hz48000
        stereo48.channels = .stereo
        stereo48.bitrateKbps = 64
        e.settings = stereo48
        e.settings.loudness = .acx
        XCTAssertEqual(e.bitrate, 128)
        XCTAssertEqual(ExportSampleRate.hz44100.title, "44.1 kHz")
        XCTAssertEqual(ExportChannels.stereo.title, "立体声")
    }

    /// 复审 M3：查不到编码器支持的码率时不缓存空结果；菜单只给 64 kbps 并提示；查询恢复后列表恢复。
    func testBitrateQueryFailureFallsBackTo64AndIsNotCached() async throws {
        let store = try await open()
        var saved = try store.project.exportSettings()
        saved.sampleRate = .hz48000
        saved.channels = .stereo
        saved.bitrateKbps = 192
        _ = try store.project.saveExportSettings(settings: saved)
        let real = ExportController.bitrateQuery
        defer {
            ExportController.bitrateQuery = real
            ExportController.resetBitrateCache()
        }
        ExportController.resetBitrateCache()
        ExportController.bitrateQuery = { _, _ in [] }
        let e = ExportController(store: store, directory: outDir)
        XCTAssertEqual(e.bitrates, [64])
        XCTAssertEqual(e.bitrate, 64)
        let notice = try XCTUnwrap(e.notice)
        XCTAssertTrue(notice.contains("查不到") && notice.contains("64 kbps"), notice)
        ExportController.bitrateQuery = real
        XCTAssertTrue(e.bitrates.contains(192), "空结果不该被缓存：\(e.bitrates)")
    }

    /// 复审 I1：声道说明写明播客立体声按整个文件测 -16 LUFS，标准、ACX 每声道与单声道一样响。
    func testStereoNoteExplainsPodcastLoudness() {
        let podcast = ExportController.channelNote(channels: .stereo, loudness: .podcast)
        XCTAssertTrue(podcast.contains("混音") && podcast.contains("双单声道"))
        XCTAssertTrue(podcast.contains("-16 LUFS") && podcast.contains("3 dB"), podcast)
        let standard = ExportController.channelNote(channels: .stereo, loudness: .standard)
        XCTAssertTrue(standard.contains("与单声道一样响"), standard)
        XCTAssertEqual(ExportController.channelNote(channels: .mono, loudness: .podcast), "")
    }

    /// 48 kHz 立体声导出：用 AVFoundation 读回，时长、声道数、采样率、章节都对。
    func testStereo48kExportReadsBackWithAVFoundation() async throws {
        let store = try await open()
        try await render(store)
        let e = ExportController(store: store, directory: outDir)
        e.settings.sampleRate = .hz48000
        e.settings.channels = .stereo
        e.bitrate = 128
        e.start()
        try await waitDone(e)
        guard case .finished(let files) = e.phase else { return XCTFail("应导出成功：\(e.phase)") }
        let file = try XCTUnwrap(files.first)
        let asset = AVURLAsset(url: URL(fileURLWithPath: file.path))
        let duration = try await asset.load(.duration)
        XCTAssertEqual(duration.seconds * 1000, Double(file.durationMs), accuracy: 2)
        let tracks = try await asset.loadTracks(withMediaType: .audio)
        let track = try XCTUnwrap(tracks.first)
        let descs = try await track.load(.formatDescriptions)
        let desc = try XCTUnwrap(descs.first)
        let asbd = try XCTUnwrap(CMAudioFormatDescriptionGetStreamBasicDescription(desc)).pointee
        XCTAssertEqual(asbd.mSampleRate, 48_000)
        XCTAssertEqual(asbd.mChannelsPerFrame, 2)
        let locales = try await asset.load(.availableChapterLocales)
        let groups = try await asset.loadChapterMetadataGroups(
            withTitleLocale: locales.first ?? Locale(identifier: "und"), containingItemsWithCommonKeys: [.commonKeyTitle])
        XCTAssertEqual(groups.count, file.chapters.count)
        for (g, c) in zip(groups, file.chapters) {
            XCTAssertEqual(g.timeRange.start.seconds * 1000, Double(c.startMs), accuracy: 2)
        }
    }

    func testMixedAndVoiceExportsDecodeWithAlignedChaptersAndSeparateChannels() async throws {
        let store = try await open()
        try await render(store, engine: ExportToneEngine())
        let url = tmp.url.appendingPathComponent("左右.wav")
        let format = try XCTUnwrap(AVAudioFormat(standardFormatWithSampleRate: 48_000, channels: 2))
        let buffer = try XCTUnwrap(AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 96_000))
        buffer.frameLength = buffer.frameCapacity
        for channel in 0...1 {
            let hz = channel == 0 ? 440.0 : 880.0
            for i in 0..<Int(buffer.frameLength) {
                buffer.floatChannelData![channel][i] = 0.2 * Float(sin(2 * .pi * hz * Double(i) / 48_000))
            }
        }
        try AVAudioFile(forWriting: url, settings: format.settings).write(from: buffer)
        let asset = try await SoundLibrary.shared.importFile(
            projectURL: store.url, fileURL: url, name: "分离测试", kind: "sfx", tags: [], license: "自制", shareable: true)
        var clip = MixSession.initial(asset)
        clip.offsetMs = 4000
        clip.gainDb = 0
        let chapter = try XCTUnwrap(store.chapters.first(where: { $0.narrate }))
        let anchor = try XCTUnwrap(store.project.segments(chapterId: chapter.id, offset: 0, limit: 1000).last)
        _ = try store.project.saveMixClip(revision: store.project.editStatus().revision, id: nil,
                                          first: anchor.id, last: anchor.id, settings: clip)
        let e = ExportController(store: store, directory: outDir)
        e.split = .wholeBook
        e.version = .both
        await e.refreshMixAvailability()
        XCTAssertEqual(e.fileCount, 2)
        e.settings.sampleRate = .hz48000
        e.settings.channels = .stereo
        e.settings.loudness = .podcast
        e.bitrate = 192
        e.start()
        try await waitDone(e)
        guard case .finished(let files) = e.phase, files.count == 2 else { return XCTFail("导出失败：\(e.phase)") }
        XCTAssertEqual(files[0].chapters, files[1].chapters)
        XCTAssertEqual(files[0].outputFrames, files[1].outputFrames)
        for (index, file) in files.enumerated() {
            let output = URL(fileURLWithPath: file.path)
            let book = AVURLAsset(url: output)
            let locales = try await book.load(.availableChapterLocales)
            let groups = try await book.loadChapterMetadataGroups(
                withTitleLocale: locales.first ?? Locale(identifier: "und"), containingItemsWithCommonKeys: [.commonKeyTitle])
            XCTAssertEqual(groups.count, file.chapters.count)
            for (group, mark) in zip(groups, file.chapters) {
                XCTAssertEqual(group.timeRange.start.seconds, Double(mark.startFrame) / 48_000, accuracy: 0.002)
            }
            let decoded = try await PeakMeter.decode(output)
            XCTAssertEqual(decoded.channels, 2)
            XCTAssertEqual(decoded.rate, 48_000)
            XCTAssertEqual(Double(decoded.pcm.count / 2), Double(file.outputFrames), accuracy: 24)
            let end = Int(try XCTUnwrap(file.chapters.dropFirst().first).startFrame)
            guard end > 72_000, decoded.pcm.count >= end * 2 else { return XCTFail("章节时长不符") }
            let first = Array(decoded.pcm.prefix(end * 2))
            XCTAssertEqual(Loudness.integrated(first, channels: 2, rate: decoded.rate), -16, accuracy: 0.8)
            for channel in 0...1 {
                let samples = PeakMeter.channel(first, channel, of: 2)
                XCTAssertLessThanOrEqual(PeakMeter.truePeak(samples), -1)
                let tail = samples[(end - 72_000)..<(end - 24_000)]
                if index == 1 {
                    XCTAssertLessThan(PeakMeter.samplePeak(Array(tail)), -60)
                } else {
                    let crossings = zip(tail, tail.dropFirst()).filter { $0.0 <= 0 && $0.1 > 0 }.count
                    XCTAssertEqual(Double(crossings), channel == 0 ? 440 : 880, accuracy: 3)
                }
            }
        }
    }
}

private final class ExportToneEngine: TtsEngine {
    func synthesize(req: TtsRequest) async throws -> TtsAudio {
        let samples = (0..<24_000).map { Float(0.18 * sin(2 * .pi * 330 * Double($0) / 24_000)) }
        return TtsAudio(sampleRate: 24_000, modelId: "qwen3-tts-0.6b-customvoice-8bit",
                        pcmF32le: samples.withUnsafeBufferPointer { Data(buffer: $0) })
    }
}
