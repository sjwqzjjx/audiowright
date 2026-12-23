// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import AWInferenceProtocol
import XCTest
@testable import Audiowright

/// 只用原创描述和本机模型。覆盖正式 XPC、素材归档、重开工程和混音定位。
@MainActor
final class GeneratedMixTests: XCTestCase {
    func testAcceptedGenerationSurvivesReopen() async throws {
        guard let root = ProcessInfo.processInfo.environment["AW_GENERATION_TEST_MODELS"] else {
            throw XCTSkip("需要本机配乐和音效模型")
        }
        let tmp = try TempDir("aw-generated-mix")
        let url = try await tmp.createProject("第一章 夜雨\n　　窗外下起了雨。木门轻轻响了两声。")
        let store = try await ProjectStore.open(url: url)
        let chapter = try XCTUnwrap(store.selectedChapterID)
        let anchor = try XCTUnwrap(store.segments.last?.id)
        let client = LiveService.makeClient(modelsRoot: root, limit: MemoryLimitBox(16384), maxLanes: MaxLanesBox(1))
        let session = MixSession(store: store, chapter: chapter)
        await session.reload()
        let requests: [GenerationRequest] = [
            .init(mode: .music, prompt: "Gentle small piano motif for an evening scene, no vocals", seconds: 10, seed: 42, modelsRoot: root),
            .init(mode: .soundEffect, prompt: "Two soft knocks on a wooden door", seconds: 3, seed: 42, modelsRoot: root)
        ]
        for request in requests {
            let audio = try await client.generate(request)
            XCTAssertGreaterThan(audio.metadata.audioSeconds, 0)
            let file = tmp.url.appendingPathComponent(request.id.uuidString + ".wav")
            try audio.wav.write(to: file)
            let asset = try await SoundLibrary.shared.addGenerated(
                projectURL: url, fileURL: file, name: request.prompt,
                kind: request.mode == .music ? "music" : "sfx", prompt: request.prompt,
                modelVersion: audio.metadata.modelVersion, parameters: ["json": audio.metadata.parameters],
                seed: 42, license: "仅限本机集成测试")
            try FileManager.default.removeItem(at: file)
            await session.insert(asset, at: anchor)
            XCTAssertNil(session.error)
            print("M6-XPC \(request.mode) audio=\(audio.metadata.audioSeconds) time=\(audio.metadata.wallSeconds) peak=\(audio.metadata.peakMB)")
        }
        let reopened = try Project.open(path: url.path)
        let clips = try reopened.mixClips(chapterId: chapter)
        let assets = try await SoundLibrary.shared.load(projectURL: url)
        XCTAssertEqual(clips.count, requests.count)
        for clip in clips {
            let asset = try XCTUnwrap(assets.first { $0.fingerprint == clip.settings.fingerprint })
            XCTAssertTrue(asset.isUsable)
            XCTAssertEqual(asset.generation?.seed, 42)
            XCTAssertEqual(clip.first, anchor)
        }
    }
}
