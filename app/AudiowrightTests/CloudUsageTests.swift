// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SQLite3
import XCTest
@testable import Audiowright

/// 设置里“本书云端用量”的核账流程：读出待核账记录 → 入账 / 未扣款 → 列表与花费跟着变。
@MainActor
final class CloudUsageTests: XCTestCase {
    private var tmp: TempDir!
    private var suite = ""
    private var model: AppModel?

    override func setUp() async throws {
        tmp = try TempDir("aw-cloud-usage")
        suite = "aw-usage-\(UUID().uuidString)"
    }

    override func tearDown() async throws {
        await model?.closeProject()
        model = nil
        UserDefaults(suiteName: suite)?.removePersistentDomain(forName: suite)
        tmp = nil
    }

    private func open(charges: [Charge] = []) async throws -> (AppModel, ProjectStore, URL) {
        let settings = AppSettings(defaults: try XCTUnwrap(UserDefaults(suiteName: suite)), persist: false)
        let recents = RecentProjectsStore(fileURL: tmp.url.appendingPathComponent("recents.json"))
        let engine = FakeEngine()
        let m = AppModel(settings: settings, recents: recents, client: nil,
                         configBox: ServiceConfigBox(settings.serviceConfig), makeEngine: { engine })
        model = m
        let url = try await tmp.createProject(TestBooks.big(chapters: 1, sentences: 2))
        for item in charges { try insertCharge(url, item) }
        await m.open(url: url)
        return (m, try XCTUnwrap(m.project, m.banner ?? "项目没有打开"), url)
    }

    private struct Charge {
        let key: String, micro: Int, state: String
    }

    /// 核心没有对外的“造一笔待核账”接口：直接写库模拟结果不明 / 已入账未保存的请求。
    /// 只能在工程打开之前写：App 独占工程库，打开期间另开连接互相看不见，还会丢掉文件锁。
    private func insertCharge(_ project: URL, _ item: Charge) throws {
        var db: OpaquePointer?
        guard sqlite3_open(project.appendingPathComponent("project.sqlite").path, &db) == SQLITE_OK else {
            throw XCTSkip("无法打开项目数据库")
        }
        defer { sqlite3_close(db) }
        sqlite3_busy_timeout(db, 2000)
        let sql = "INSERT INTO cloud_charge(book_id, render_key, chars, micro, state) "
            + "SELECT id, '\(item.key)', 100, \(item.micro), '\(item.state)' FROM book LIMIT 1"
        var error: UnsafeMutablePointer<CChar>?
        let rc = sqlite3_exec(db, sql, nil, nil, &error)
        let message = error.map { String(cString: $0) } ?? ""
        sqlite3_free(error)
        XCTAssertEqual(rc, SQLITE_OK, message)
    }

    func testResolvingChargesUpdatesListAndSpend() async throws {
        let (m, store, _) = try await open(charges: [Charge(key: "k-unknown", micro: 1500, state: "unknown"),
                                                     Charge(key: "k-charged", micro: 2000, state: "charged")])
        let usage = CloudUsageModel(store: store)
        await usage.refresh(model: m)
        XCTAssertFalse(usage.readFailed)
        XCTAssertEqual(usage.pending.count, 2)
        let spent = try XCTUnwrap(usage.spend).spentMicroYuan
        let unknown = try XCTUnwrap(usage.pending.first { !$0.charged })
        let charged = try XCTUnwrap(usage.pending.first { $0.charged })

        usage.selected = unknown
        await usage.resolve(unknown, charged: true, model: m)
        XCTAssertNil(usage.warning)
        XCTAssertEqual(usage.revision, 1)
        XCTAssertFalse(usage.updating)
        XCTAssertEqual(usage.pending.map(\.id), [charged.id], "核过的记录应从列表消失")
        XCTAssertEqual(usage.spend?.spentMicroYuan, spent + 1500, "已扣款应按原估算入账")

        // 已入账的记录不能按“未扣款”解锁
        await usage.resolve(charged, charged: false, model: m)
        XCTAssertNotNil(usage.warning)
        XCTAssertEqual(usage.pending.map(\.id), [charged.id])

        await usage.resolve(charged, charged: true, model: m)
        XCTAssertNil(usage.warning)
        XCTAssertTrue(usage.pending.isEmpty)
        XCTAssertEqual(usage.spend?.spentMicroYuan, spent + 1500, "已入账的记录不能重复记账")
    }

    /// 用户主动取消不再进待核账：说明里写明只有超时、断线等结果不明的请求才需要核账。
    func testPendingNoteSaysCancellationNeedsNoReconciliation() {
        let note = CloudUsageModel.pendingNote
        XCTAssertTrue(note.contains("超时") && note.contains("断线"), note)
        XCTAssertTrue(note.contains("主动取消") && note.contains("不会出现在这里"), note)
    }

    /// 项目切换后旧视图的核账不再写入。
    func testResolveIgnoredAfterProjectSwitch() async throws {
        let (m, store, _) = try await open(charges: [Charge(key: "k-unknown", micro: 1500, state: "unknown")])
        let usage = CloudUsageModel(store: store)
        await usage.refresh(model: m)
        let item = try XCTUnwrap(usage.pending.first)
        await m.closeProject()
        await usage.resolve(item, charged: false, model: m)
        XCTAssertEqual(usage.revision, 0)
        XCTAssertEqual(try store.project.pendingCloudCharges().count, 1)
    }
}
