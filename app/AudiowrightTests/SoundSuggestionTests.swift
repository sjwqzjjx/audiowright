// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import XCTest
@testable import Audiowright

final class SoundSuggestionTests: XCTestCase {
    func testSparseSuggestionsPreserveEditsAndReportReviewMetrics() throws {
        let lines = ["他敲门。", "她又敲门。", "窗外下雨了。", "雨声越来越大。", "他再次敲门。"]
            .enumerated().map { SoundLine(segmentID: Int64($0.offset), uid: "句\($0.offset)",
                                          text: $0.element, dialogue: false) }
        let consent = Set(lines.map(\.uid))
        var suggestions = try SoundDirector.analyze(lines, consent: consent, previous: [])
        XCTAssertEqual(suggestions.map(\.event), ["敲门", "雨声", "敲门"])
        for i in suggestions.indices { suggestions[i].insertedFingerprint = "同一音频" }
        suggestions[0].errorMS = -80
        suggestions[1].errorMS = 120
        suggestions[1].state = .muted
        suggestions[1].manuallyRemoved = true
        suggestions[2].masksDialogue = true
        suggestions[2].intensity = 0.2
        var review = SoundReview()
        review.merge(suggestions, lines: lines, duration: 300)
        let again = try SoundDirector.analyze(lines, consent: consent, previous: review.items)
        review.merge(again, lines: lines, duration: 300)
        XCTAssertEqual(review.items, suggestions)
        XCTAssertEqual(review.deletionsPerTenMinutes, 2, accuracy: 0.0001)
        XCTAssertEqual(review.repeats, 1)
        XCTAssertEqual(review.meanErrorMS, 100)
        XCTAssertEqual(review.items.filter(\.masksDialogue).count, 1)
    }

    func testIndependentConsentAndNonEvents() throws {
        let sentences = ["小王推开了门。", "别敲门。", "昨天他敲门。", "他回忆起自己敲门。", "他想象自己敲门。",
                         "心跳像敲门一样。", "她说有人敲门。", "Don't knock on the door.", "He opened the door."]
        let lines = sentences.enumerated().map {
            SoundLine(segmentID: Int64($0.offset), uid: "句\($0.offset)", text: $0.element, dialogue: false)
        }
        XCTAssertThrowsError(try SoundDirector.analyze(lines, consent: [], previous: []))
        XCTAssertThrowsError(try SoundDirector.analyze(lines, consent: ["句0"], previous: []))
        let results = try SoundDirector.analyze(lines, consent: Set(lines.map(\.uid)), previous: [])
        XCTAssertEqual(results.map(\.event), ["开门", "敲门", "敲门", "敲门", "敲门", "敲门", "敲门", "敲门", "开门"])
        XCTAssertEqual(results.filter(\.occurred).map(\.segmentID), [0, 8])
        XCTAssertEqual(results.first?.subject, "小王")
        XCTAssertEqual(results[2].tense, "过去")
        XCTAssertFalse(results[1].canGenerate(in: []))
    }

    func testReviewSurvivesReanalysisAndGenerationRequiresAcceptanceAndNoMatch() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let sounds = try await SoundLibrary.shared.load(projectURL: root)
        let lines = [SoundLine(segmentID: 1, uid: "a", text: "他敲了敲门。", dialogue: false),
                     SoundLine(segmentID: 2, uid: "b", text: "玻璃碎了。", dialogue: false)]
        var results = try SoundDirector.analyze(lines, consent: ["a", "b"], previous: [])
        XCTAssertFalse(results[1].canGenerate(in: sounds))
        results[1].state = .accepted
        XCTAssertTrue(results[1].canGenerate(in: sounds))
        results[0].state = .accepted
        XCTAssertFalse(results[0].canGenerate(in: sounds))
        results[0].state = .rejected
        results[0].reason = "与台词重复"
        results[1].prompt = "远处玻璃轻响"
        let again = try SoundDirector.analyze(lines, consent: ["a", "b"], previous: results)
        XCTAssertEqual(again, results)
        let recycled = SoundLine(segmentID: 1, uid: "新身份", text: lines[0].text, dialogue: false)
        let fresh = try SoundDirector.analyze([recycled], consent: ["新身份"], previous: results)
        XCTAssertEqual(fresh.first?.state, .pending)
    }

    func testInsertedOnceUntilTheTrackIsRemoved() throws {
        let line = SoundLine(segmentID: 7, uid: "a", text: "他敲了敲门。", dialogue: false)
        var review = SoundReview()
        review.items = try SoundDirector.analyze([line], consent: ["a"], previous: [])
        review.items[0].state = .accepted
        XCTAssertNil(review.items[0].trackID)
        review.items[0] = review.items[0].inserted(track: 42, fingerprint: "音频")
        let track = SoundTrack(id: 42, segmentID: 7, kind: "sfx", fingerprint: "音频")
        XCTAssertEqual(review.reconciled(with: [track]), review)
        // 原文小改后重新分析，仍记得已经插过。
        let edited = SoundLine(segmentID: 7, uid: "a", text: "他又敲了敲门。", dialogue: false)
        XCTAssertEqual(try SoundDirector.analyze([edited], consent: ["a"], previous: review.items).first?.trackID, 42)
        let removed = review.reconciled(with: [])
        XCTAssertNil(removed.items[0].trackID)
        XCTAssertTrue(removed.items[0].manuallyRemoved)
        // 旧记录没有音轨 id，按同句同类音轨认领，且一条音轨只认一次。
        var legacy = removed
        legacy.items[0].manuallyRemoved = false
        XCTAssertEqual(legacy.reconciled(with: [track]).items[0].trackID, 42)
        XCTAssertNil(legacy.reconciled(with: [SoundTrack(id: 1, segmentID: 8, kind: "sfx", fingerprint: "音频")]).items[0].trackID)
    }

    func testIntensityIsTheInsertGainAndDefaultsToNoChange() throws {
        let line = SoundLine(segmentID: 7, uid: "a", text: "他敲了敲门。", dialogue: false)
        var item = try XCTUnwrap(SoundDirector.analyze([line], consent: ["a"], previous: []).first)
        XCTAssertEqual(item.gainOffset, 0)
        item.intensity = SoundSuggestion.intensities.upperBound
        XCTAssertEqual(item.gainOffset, 12)
        item.intensity = SoundSuggestion.intensities.lowerBound
        XCTAssertEqual(item.gainOffset, -7)
    }

    func testWholeChapterAnalysisDropsDeletedSentences() throws {
        let lines = ["他敲门。", "玻璃碎了。"].enumerated().map {
            SoundLine(segmentID: Int64($0.offset), uid: "句\($0.offset)", text: $0.element, dialogue: false)
        }
        var review = SoundReview()
        review.merge(try SoundDirector.analyze(lines, consent: ["句0", "句1"], previous: []), lines: lines, duration: 60)
        let rest = [lines[1]]
        let results = try SoundDirector.analyze(rest, consent: ["句1"], previous: review.items)
        var part = review
        part.merge(results, lines: rest, duration: 30)
        XCTAssertEqual(part.items.count, 2, "只分析选句时不动其他句子")
        review.merge(results, lines: rest, duration: 30, wholeChapter: true)
        XCTAssertEqual(review.items.map(\.uid), ["句1"])
        XCTAssertEqual(review.seconds, ["句1": 30])
    }

    /// 夹具说明见 scripts/fixtures/sound/SOURCES.md。
    func testRecognizerStaysWithinErrorLimits() throws {
        let folder = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("../../scripts/fixtures/sound").standardizedFileURL
        for (name, count) in [("hard", 86), ("written", 240), ("public", 240), ("recheck", 72)] {
            let text = try String(contentsOf: folder.appendingPathComponent(name + ".tsv"), encoding: .utf8)
            var missed: [String] = [], wrong: [String] = [], positives = 0, negatives = 0
            for row in text.split(separator: "\n") {
                let columns = row.components(separatedBy: "\t")
                let want = Set(columns[1].split(separator: "|").map(String.init)).subtracting(["-"])
                let got = Set(SoundRecognizer.recognize(columns[0]).filter(\.occurred).map(\.event))
                    .subtracting(["紧张", "舒缓"])
                if want.isEmpty {
                    negatives += 1
                    if !got.isEmpty { wrong.append(columns[0]) }
                } else {
                    positives += 1
                    if want.isDisjoint(with: got) { missed.append(columns[0]) }
                }
            }
            XCTAssertEqual(positives + negatives, count, name)
            XCTAssertLessThanOrEqual(Double(wrong.count), Double(negatives) * 0.15, "\(name) 误报：\(wrong)")
            XCTAssertLessThanOrEqual(Double(missed.count), Double(positives) * 0.3, "\(name) 漏报：\(missed)")
        }
    }
}
