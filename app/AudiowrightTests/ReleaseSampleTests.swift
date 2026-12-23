// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SQLite3
import XCTest
@testable import Audiowright

private final class ReleaseTestSpeech: TtsEngine {
    func synthesize(req: TtsRequest) async throws -> TtsAudio {
        TtsAudio(sampleRate: 24_000, modelId: "test-speech", pcmF32le: Data(count: 9_600))
    }
}

final class ReleaseSampleTests: XCTestCase, @unchecked Sendable {
    func testMigrationFailureLeavesOriginalProjectRecoverable() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        let url = try await ReleaseSample.journey.create(in: root, engine: ReleaseTestSpeech())
        let path = url.appendingPathComponent("project.sqlite").path
        func execute(_ sql: String) throws {
            var db: OpaquePointer?
            defer { sqlite3_close(db) }
            // shutdown 已释放渲染锁，SQLite 仍可能在关闭最后的 WAL 连接。
            // 与工程连接一样最多等待五秒，先取得写锁再原子地布置或清除故障。
            guard sqlite3_open_v2(path, &db, SQLITE_OPEN_READWRITE, nil) == SQLITE_OK,
                  sqlite3_busy_timeout(db, 5_000) == SQLITE_OK,
                  sqlite3_exec(db, "BEGIN IMMEDIATE;\n\(sql)\nCOMMIT;", nil, nil, nil) == SQLITE_OK
            else { throw ReleaseDownload.Failure(String(cString: sqlite3_errmsg(db))) }
        }
        // 在写入版本号时失败，检查同一事务内创建的表也已回滚。
        try execute("""
            DROP TABLE render_manifest;
            DROP TABLE IF EXISTS mix_event;
            UPDATE schema_version SET version=13;
            CREATE TRIGGER fail_upgrade BEFORE UPDATE ON schema_version
              BEGIN SELECT RAISE(ABORT, '测试迁移中断'); END;
            """)
        XCTAssertThrowsError(try Project.open(path: url.path)) { error in
            guard case ProjectError.Io(let message) = error, message.contains("ConstraintViolation")
            else { return XCTFail("应由迁移触发器中断，实际错误为 \(error)") }
        }
        try execute("""
            CREATE TEMP TABLE guard_version (v INTEGER NOT NULL CHECK(v=13));
            INSERT INTO guard_version VALUES ((SELECT version FROM schema_version));
            CREATE TABLE render_manifest (id INTEGER);
            DROP TABLE render_manifest;
            DROP TRIGGER fail_upgrade;
            """)
        let reopened = try Project.open(path: url.path)
        let status = try reopened.bookRenderStatus()
        XCTAssertGreaterThan(status.total, 2)
        XCTAssertEqual(status.ready, status.total)
    }

    func testBothBooksOpenOfflineAndLeaveExistingCopiesAlone() async throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: root) }
        for sample in ReleaseSample.allCases {
            let url = try await sample.create(in: root, engine: ReleaseTestSpeech())
            let project = try Project.open(path: url.path)
            let status = try project.bookRenderStatus()
            XCTAssertGreaterThan(status.total, 2)
            XCTAssertEqual(status.total, status.ready)
            let chapter = try XCTUnwrap(project.chapters().first)
            let lines = try project.segments(chapterId: chapter.id, offset: 0, limit: 100)
            XCTAssertGreaterThan(Set(lines.compactMap(\.characterId)).count, 1)
            for line in lines where line.kind != .pause {
                XCTAssertNotNil(try project.segmentAudioPath(segmentId: line.id))
            }
            let second = try await sample.create(in: root, engine: ReleaseTestSpeech())
            XCTAssertNotEqual(url, second)
            XCTAssertTrue(FileManager.default.fileExists(atPath: url.path))
        }
    }
}
