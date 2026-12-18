// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import Testing
import AWInferenceProtocol
@testable import AWInference

struct ModelCatalogTests {
    func makeRoot() throws -> URL { try TestModels.makeRoot() }

    @discardableResult
    func install(_ id: ModelID, in root: URL, snapshots: [(String, Bool, TimeInterval)] = [("a", true, 0)],
                 incomplete: Bool = false) throws -> URL {
        try TestModels.install(id, in: root, snapshots: snapshots, incomplete: incomplete)
    }

    @Test func picksNewestCompleteSnapshot() throws {
        let root = try makeRoot(); defer { try? FileManager.default.removeItem(at: root) }
        try install(.qwen3CustomVoice0_6B, in: root, snapshots: [("old", true, 0), ("new", false, 100)])
        let info = try #require(ModelCatalog(root: root).find(.qwen3CustomVoice0_6B))
        #expect(info.directory.lastPathComponent == "old")
    }

    @Test func picksNewerWhenBothComplete() throws {
        let root = try makeRoot(); defer { try? FileManager.default.removeItem(at: root) }
        try install(.qwen3CustomVoice0_6B, in: root, snapshots: [("old", true, 0), ("new", true, 100)])
        let info = try #require(ModelCatalog(root: root).find(.qwen3CustomVoice0_6B))
        #expect(info.directory.lastPathComponent == "new")
    }

    @Test func skipsRepoWithIncompleteBlobs() throws {
        let root = try makeRoot(); defer { try? FileManager.default.removeItem(at: root) }
        try install(.qwen3CustomVoice0_6B, in: root, incomplete: true)
        #expect(ModelCatalog(root: root).find(.qwen3CustomVoice0_6B) == nil)
    }

    @Test func readsVoicesAndLanguagesLowercased() throws {
        let root = try makeRoot(); defer { try? FileManager.default.removeItem(at: root) }
        try install(.qwen3CustomVoice0_6B, in: root)
        let info = try #require(ModelCatalog(root: root).find(.qwen3CustomVoice0_6B))
        #expect(info.config.voices == ["ryan", "vivian"])
        #expect(info.config.languages == ["chinese", "english"])
    }

    @Test func degradesTo0_6BWhen1_7BMissing() throws {
        let root = try makeRoot(); defer { try? FileManager.default.removeItem(at: root) }
        try install(.qwen3CustomVoice0_6B, in: root)
        let r = try ModelCatalog(root: root).resolve(limitMB: 32768, requested: nil)
        #expect(r.info.id == .qwen3CustomVoice0_6B)
        #expect(r.lanes == 2)
        #expect(r.degradedReason == "缺少 1.7B 模型，已改用 0.6B")
        let four = try ModelCatalog(root: root).resolve(limitMB: 32768, requested: nil, maxLanes: 4)
        #expect(four.lanes == 4)
    }

    @Test func resolvesAuto1_7BWithoutDegradation() throws {
        let root = try makeRoot(); defer { try? FileManager.default.removeItem(at: root) }
        try install(.qwen3CustomVoice1_7B, in: root)
        let r = try ModelCatalog(root: root).resolve(limitMB: 16384, requested: nil)
        #expect(r.info.id == .qwen3CustomVoice1_7B)
        #expect(r.lanes == 2)
        #expect(r.degradedReason == nil)
        let four = try ModelCatalog(root: root).resolve(limitMB: 16384, requested: nil, maxLanes: 4)
        #expect(four.lanes == 3)
    }

    @Test func explicitMissingModelIsNotFound() throws {
        let root = try makeRoot(); defer { try? FileManager.default.removeItem(at: root) }
        try install(.qwen3CustomVoice0_6B, in: root)
        #expect(throws: InferenceError.self) {
            try ModelCatalog(root: root).resolve(limitMB: 32768, requested: .qwen3CustomVoice1_7B)
        }
        do { _ = try ModelCatalog(root: root).resolve(limitMB: 32768, requested: .qwen3CustomVoice1_7B) }
        catch { #expect(error.kind == .modelNotFound) }
    }

    @Test func nothingInstalledIsNotFound() throws {
        let root = try makeRoot(); defer { try? FileManager.default.removeItem(at: root) }
        do {
            _ = try ModelCatalog(root: root).resolve(limitMB: 8192, requested: nil)
            Issue.record("应当抛错")
        } catch {
            #expect(error.kind == .modelNotFound)
            #expect(error.message.contains(root.path))
        }
    }

    @Test func brokenConfigIsLoadFailed() throws {
        let root = try makeRoot(); defer { try? FileManager.default.removeItem(at: root) }
        let repo = try install(.qwen3CustomVoice0_6B, in: root)
        try Data("{}".utf8).write(to: repo.appendingPathComponent("snapshots/a/config.json"))
        do {
            _ = try ModelCatalog(root: root).resolve(limitMB: 4096, requested: nil)
            Issue.record("应当抛错")
        } catch {
            #expect(error.kind == .modelLoadFailed)
        }
    }

    /// 唯一允许读真实文件的测试：仓库 models/hub 存在时校验 0.6B 的 9 个音色。
    @Test func realLocalModelsIfPresent() throws {
        var url = URL(fileURLWithPath: #filePath)
        for _ in 0..<6 { url.deleteLastPathComponent() }
        let hub = url.appendingPathComponent("models/hub")
        guard FileManager.default.fileExists(atPath: hub.path) else { return }
        #expect(hub.path.hasSuffix("audiowright/models/hub"))
        guard let info = ModelCatalog(root: hub).find(.qwen3CustomVoice0_6B) else { return }
        #expect(info.config.voices == ["aiden", "dylan", "eric", "ono_anna", "ryan", "serena", "sohee", "uncle_fu", "vivian"])
    }
}
