// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWInferenceProtocol
import XCTest
@testable import Audiowright

@MainActor
final class AppSettingsTests: XCTestCase {
    private var suiteName = ""
    private var defaults: UserDefaults!

    override func setUp() async throws {
        suiteName = "aw-test-\(UUID().uuidString)"
        defaults = UserDefaults(suiteName: suiteName)
    }

    override func tearDown() async throws {
        defaults.removePersistentDomain(forName: suiteName)
    }

    func testDefaults() {
        let s = AppSettings(defaults: defaults)
        XCTAssertEqual(s.themeID, "graphite")
        XCTAssertTrue(s.isDark)
        XCTAssertEqual(s.projectsDirectory.lastPathComponent, "Audiowright")
        XCTAssertEqual(s.projectsDirectory.deletingLastPathComponent().lastPathComponent, "Documents")
        XCTAssertTrue(s.autoScroll)
    }

    func testRetiredThemeFallsBack() {
        defaults.set("celadon", forKey: AppSettings.themeKey)
        XCTAssertEqual(AppSettings(defaults: defaults).themeID, "graphite")
    }

    func testRenderProfileSmallMemory() {
        let s = AppSettings(defaults: defaults)
        s.memoryLimitMB = 4096
        XCTAssertEqual(s.renderProfile.modelID, .qwen3CustomVoice0_6B)
        XCTAssertEqual(s.renderProfile.lanes, 1)
    }

    func testRenderProfileDefaultLanes() {
        let s = AppSettings(defaults: defaults)
        s.memoryLimitMB = 16384
        s.maxLanes = nil
        XCTAssertEqual(s.renderProfile.modelID, .qwen3CustomVoice1_7B)
        XCTAssertEqual(s.renderProfile.lanes, 2)
    }

    func testPersistRoundTrip() {
        let s = AppSettings(defaults: defaults)
        s.themeID = "abyss"
        s.maxLanes = 3
        s.isDark = false
        let again = AppSettings(defaults: defaults)
        XCTAssertEqual(again.themeID, "abyss")
        XCTAssertEqual(again.maxLanes, 3)
        XCTAssertFalse(again.isDark)
    }

    func testNoPersistDoesNotWrite() {
        let s = AppSettings(defaults: defaults, persist: false)
        s.themeID = "abyss"
        XCTAssertEqual(AppSettings(defaults: defaults).themeID, "graphite")
    }
}
