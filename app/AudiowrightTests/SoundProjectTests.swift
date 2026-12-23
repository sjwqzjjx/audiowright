// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation
import XCTest
@testable import Audiowright

@MainActor
final class SoundProjectTests: XCTestCase {
    func testShareUsesTheSnapshotAndKeepsTheAnalysisPrivate() async throws {
        let tmp = try TempDir("aw-sound-share")
        let root = try await tmp.createProject(TestBooks.small)
        let project = try Project.open(path: root.path)
        let chapter = try XCTUnwrap(project.chapters().first)
        let first = try XCTUnwrap(project.segments(chapterId: chapter.id, offset: 0, limit: 20).first { $0.kind == .dialogue })
        let sounds = try await SoundLibrary.shared.load(projectURL: root)
        let door = try XCTUnwrap(sounds.first { $0.matches("敲门") })
        let settings = MixSettings(fingerprint: door.fingerprint, name: door.name, kind: door.kind, frames: door.frames,
            rangeMode: "once", offsetMs: 0, durationMs: 5000, gainDb: 0, pan: 0, fadeInMs: 0, fadeOutMs: 0,
            looping: false, loopStart: 0, loopEnd: 0, crossfadeMs: 0, freeTail: false, muted: false,
            duckDb: 0, attackMs: 80, releaseMs: 400, lookaheadMs: 80, holdMs: 180)
        _ = try project.saveMixClip(revision: project.editStatus().revision, id: nil, first: first.id,
                                    last: first.id, settings: settings)
        try await SoundLibrary.shared.saveReview(SoundReview(), projectURL: root, chapterID: chapter.id)
        let usage = try SoundUsage.read(door, library: sounds, project: project)
        XCTAssertEqual(usage.tracks, 1)
        XCTAssertTrue(usage.message.contains("1 条音轨"))
        var review = SoundReview()
        let line = SoundLine(segmentID: first.id, uid: "甲", text: "他敲门。", dialogue: false)
        review.items = try SoundDirector.analyze([line], consent: ["甲"], previous: [])
        review.items[0].state = .accepted
        let clips = try project.mixClips(chapterId: chapter.id)
        XCTAssertEqual(review.reconciled(with: clips.map(SoundTrack.init)).items[0].trackID, clips[0].id)
        let vault = VoiceVault(root: tmp.url.appendingPathComponent("空库"))
        // 内置 CC0 音效不用勾选，用到就带上。
        for optIn in [true, false] {
            let dest = tmp.url.appendingPathComponent(UUID().uuidString)
            try VoiceProjectShare.export(project: project, source: root, destination: dest, selectedVoiceIDs: [],
                                         selectedSoundIDs: optIn ? Set(sounds.map(\.id)) : [], vault: vault)
            let copy = dest.appendingPathComponent("共享项目.awproj")
            let shared = try Project.open(path: copy.path)
            XCTAssertEqual(try shared.mixClips(chapterId: chapter.id).first?.settings.fingerprint, door.fingerprint)
            let folder = copy.appendingPathComponent("sounds")
            let files = try FileManager.default.contentsOfDirectory(atPath: folder.path)
            XCTAssertEqual(Set(files), ["index.json", door.fingerprint + ".f32"])
            XCTAssertEqual(try Data(contentsOf: door.rawURL(in: root)), try Data(contentsOf: door.rawURL(in: copy)))
        }
    }

    func testSceneScopeAndStaleSentence() async throws {
        let tmp = try TempDir("aw-sound-scene")
        let root = try await tmp.createProject("第一章 初见\n甲敲门。\n乙开门。\n丙进门。\n")
        let project = try Project.open(path: root.path)
        let chapter = try XCTUnwrap(project.chapters().first)
        let lines = try project.segments(chapterId: chapter.id, offset: 0, limit: 10).filter { $0.kind == .narration }
        XCTAssertEqual(lines.count, 3)
        for i in [1, 2] {
            try project.saveScene(start: lines[i].id, place: "门口", moment: "", people: "", locked: true)
        }
        let scope = SoundAnalysis(chapterID: chapter.id, title: chapter.title, scope: .scene, selected: lines[1].id,
                                  revision: try project.editStatus().revision, estimatedSeconds: 0)
        let (scene, seconds) = try scope.read(project)
        XCTAssertEqual(scene.map(\.segmentID), [lines[1].id])
        var review = SoundReview()
        let suggestions = try SoundDirector.analyze(scene, consent: Set(scene.map(\.uid)), previous: [])
        review.merge(suggestions, lines: scene, duration: seconds)
        let first = try XCTUnwrap(review.items.first)
        try first.validateAnchor(in: project, chapterID: chapter.id)
        try await SoundLibrary.shared.saveReview(review, projectURL: root, chapterID: chapter.id)
        let saved = try await SoundLibrary.shared.review(projectURL: root, chapterID: chapter.id)
        XCTAssertEqual(saved, review)
        _ = try project.updateSegmentText(id: first.segmentID, newRaw: "乙没有开门。")
        XCTAssertThrowsError(try first.validateAnchor(in: project, chapterID: chapter.id))
        XCTAssertThrowsError(try scope.read(project))
    }
}
