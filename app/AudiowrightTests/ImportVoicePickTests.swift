// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AppKit
import SwiftUI
import XCTest
@testable import Audiowright

/// 测试窗口不抢用户的焦点，所以要接收未激活窗口的第一次点击。
private final class ClickableView<Content: View>: NSHostingView<Content> {
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
}

/// 导入向导里选旁白：在真实窗口里点卡片，核对选中的声音。
@MainActor
final class ImportVoicePickTests: XCTestCase {
    private let size = CGSize(width: 300, height: 64)

    private func pick(at x: CGFloat) async throws -> String {
        let settings = AppSettings(defaults: .standard, persist: false)
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("aw-pick-\(UUID().uuidString)")
        let model = AppModel(settings: settings, recents: RecentProjectsStore(fileURL: folder.appendingPathComponent("r.json")),
                             client: nil, configBox: ServiceConfigBox(settings.serviceConfig), makeEngine: { FakeEngine() })
        let store = ImportStore(projectsDirectory: folder)
        let view = VoicePickCard(voice: VoiceCatalog.option("qwen3:dylan"), store: store)
            .environment(model).environment(\.palette, model.palette).frame(width: size.width, height: size.height)
        let window = NSWindow(contentRect: CGRect(origin: .zero, size: size), styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        window.contentView = ClickableView(rootView: view)
        window.orderFrontRegardless()
        defer { window.close() }
        try await Task.sleep(for: .milliseconds(200))
        for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
            let event = try XCTUnwrap(NSEvent.mouseEvent(
                with: type, location: CGPoint(x: x, y: size.height / 2), modifierFlags: [],
                timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber, context: nil,
                eventNumber: 1, clickCount: 1, pressure: 1))
            window.sendEvent(event)
            try await Task.sleep(for: .milliseconds(100))
        }
        model.voicePreview.stop()
        return store.voiceID
    }

    func testClickingAnywhereOnTheCardPicksTheVoice() async throws {
        for (place, x) in [("头像", 26), ("名字", 80), ("空白", 220)] as [(String, CGFloat)] {
            let picked = try await pick(at: x)
            XCTAssertEqual(picked, "qwen3:dylan", place)
        }
    }

    /// 听过、觉得满意就直接点“开始制作”，不能悄悄用回默认声音。
    func testAuditioningPicksTheVoiceToo() async throws {
        let picked = try await pick(at: size.width - 24)
        XCTAssertEqual(picked, "qwen3:dylan")
    }
}
