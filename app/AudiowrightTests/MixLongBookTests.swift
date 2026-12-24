// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import XCTest
@testable import Audiowright

@MainActor
final class MixLongBookTests: XCTestCase {
    /// 书稿 64 章，仅读取首章的就绪音频。记录提交增益到取回新音频块的耗时，不计扬声器延时。
    func testConcurrentStemExportAndReviewDuringMixEdits() async throws {
        let tmp = try TempDir("aw-mix-load")
        let url = try await tmp.createProject(TestBooks.big(chapters: 64, sentences: 80))
        let store = try await ProjectStore.open(url: url)
        let engine = FakeEngine(delay: .milliseconds(1))
        let controller = RenderController(store: store, engine: engine,
                                          profile: RenderProfile(modelID: .qwen3CustomVoice0_6B, lanes: 2))
        _ = await controller.start()
        await controller.renderCurrentChapter()
        do {
            let chapter = try XCTUnwrap(store.selectedChapterID)
            try await waitUntil("首章音频就绪", timeout: 30) {
                store.chapterStatus[chapter].map { $0.ready == $0.total && $0.total > 0 } ?? false
            }
            await controller.shutdown()
            let calls = engine.callCount
            let project = store.project
            let assets = try await SoundLibrary.shared.load(projectURL: url)
            let rain = try XCTUnwrap(assets.first { $0.kind == "ambience" })
            var bed = MixSession.initial(rain)
            bed.rangeMode = "chapter"
            bed.fadeInMs = 0
            let first = try XCTUnwrap(store.segments.first?.id)
            let key = try project.saveMixClip(revision: project.editStatus().revision, id: nil,
                                              first: first, last: first, settings: bed)
            let path = tmp.url.appendingPathComponent("输出").path
            let export = Task.detached {
                try project.exportStems(chapterId: chapter, destination: path, cancel: CancelToken())
            }
            var ms: [Double] = []
            for n in 0..<30 {
                bed.pan = n.isMultiple(of: 2) ? -1 : 1
                let settings = bed
                let start = ContinuousClock.now
                let frame = try await Task.detached {
                    let rev = try project.editStatus().revision
                    _ = try project.saveMixClip(revision: rev, id: key, first: first, last: first, settings: settings)
                    let stream = try ChapterStream.openWith(project: project, chapterId: chapter, startMs: UInt64(2000+n*190),
                                                            opts: StreamOptions(skipFailed: true))
                    return try stream.nextBlock(maxMs: 125)
                }.value
                let elapsed = start.duration(to: .now).components
                ms.append(Double(elapsed.seconds)*1000 + Double(elapsed.attoseconds)/1e15)
                XCTAssertEqual(frame.channels, 2)
                XCTAssertEqual(frame.pcmF32le.count, 6000*8)
                let peaks = frame.pcmF32le.withUnsafeBytes { raw -> [Float] in
                    var peaks: [Float] = [0,0]
                    for i in 0..<(raw.count/4) {
                        peaks[i % 2] = max(peaks[i % 2], abs(raw.loadUnaligned(fromByteOffset: i*4, as: Float.self)))
                    }
                    return peaks
                }
                let side = n % 2
                XCTAssertGreaterThan(peaks[side], 0)
                XCTAssertEqual(peaks[1-side], 0)
                _ = try project.reviewVersion()
                if n % 5 == 0 {
                    try project.replayEdit(revision: project.editStatus().revision, redo: false)
                    try project.replayEdit(revision: project.editStatus().revision, redo: true)
                }
            }
            let delivery = try await export.value
            XCTAssertGreaterThan(delivery.frames, 48000*10)
            XCTAssertTrue(delivery.files.contains("ambience.wav"))
            XCTAssertEqual(engine.callCount, calls)
            XCTAssertEqual(try project.mixClips(chapterId: chapter).first?.settings.pan, bed.pan)
            print(String(format: "M7-MIX 64x80 edits=30 p50=%.2fms p95=%.2fms", ms.sorted()[14], ms.sorted()[28]))
        } catch {
            await controller.shutdown()
            throw error
        }
    }
}
