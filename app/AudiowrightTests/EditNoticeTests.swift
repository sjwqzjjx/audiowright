// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SQLite3
import XCTest
@testable import Audiowright

/// 历史说明（改动太多、朗读规则升级）可以点“知道了”关掉，重新打开也不再显示。
@MainActor
final class EditNoticeTests: XCTestCase {
    /// 核心只在改动过多或规则升级时写说明：测试直接写库模拟。
    private func setNotice(_ project: URL, _ text: String) throws {
        var db: OpaquePointer?
        guard sqlite3_open(project.appendingPathComponent("project.sqlite").path, &db) == SQLITE_OK else {
            throw XCTSkip("无法打开项目数据库")
        }
        defer { sqlite3_close(db) }
        sqlite3_busy_timeout(db, 2000)
        var error: UnsafeMutablePointer<CChar>?
        let rc = sqlite3_exec(db, "UPDATE edit_state SET notice = '\(text)'", nil, nil, &error)
        let message = error.map { String(cString: $0) } ?? ""
        sqlite3_free(error)
        XCTAssertEqual(rc, SQLITE_OK, message)
    }

    func testDismissedNoticeStaysHidden() async throws {
        let tmp = try TempDir("aw-edit-notice")
        defer { withExtendedLifetime(tmp) {} }
        let url = try await tmp.createProject(CastingFlowTests.book)
        try setNotice(url, "朗读文本规则已升级")
        let store = try await ProjectStore.open(url: url)
        let session = EditingSession(store)
        await session.load()
        XCTAssertEqual(session.history?.notice, "朗读文本规则已升级")
        let revision = session.history?.revision
        await session.dismissHistoryNotice()
        XCTAssertNil(session.history?.notice)
        XCTAssertEqual(session.history?.revision, revision, "关掉说明不是一次编辑")
        let reopened = EditingSession(try await ProjectStore.open(url: url))
        await reopened.load()
        XCTAssertNil(reopened.history?.notice, "重新打开后不应再显示")
    }
}
