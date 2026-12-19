// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import Testing
import AWInferenceProtocol
@testable import AWInference

struct LlmCatalogTests {
    private func root(_ models: [LlmModelID], incomplete: Bool = false) throws -> URL {
        let root = try TestModels.makeRoot()
        for id in models { try TestModels.installLlm(id, in: root, incomplete: incomplete) }
        return root
    }

    @Test func llmEstimates() {
        #expect(MemoryBudget.estimatedPeakMB(LlmModelID.qwen3_4B) == 3300)
        #expect(MemoryBudget.estimatedPeakMB(LlmModelID.qwen3_1_7B) == 2300)
    }

    @Test func llmPlanThreshold() {
        #expect(MemoryBudget.llmPlan(limitMB: 4096) == .qwen3_1_7B)
        #expect(MemoryBudget.llmPlan(limitMB: 6899) == .qwen3_1_7B)
        #expect(MemoryBudget.llmPlan(limitMB: 6900) == .qwen3_4B)
        #expect(MemoryBudget.llmPlan(limitMB: 16384) == .qwen3_4B)
    }

    @Test func resolveLlmPrefersPlan() throws {
        let r = try root([.qwen3_4B, .qwen3_1_7B])
        defer { try? FileManager.default.removeItem(at: r) }
        let catalog = ModelCatalog(root: r)
        let small = try catalog.resolveLlm(limitMB: 4096)
        #expect(small.info.id == .qwen3_1_7B)
        #expect(small.degradedReason == nil)
        #expect(small.info.directory.lastPathComponent == "s1")
        #expect(try catalog.resolveLlm(limitMB: 16384).info.id == .qwen3_4B)
    }

    @Test func resolveLlmFallsBack() throws {
        let only4B = try root([.qwen3_4B])
        let only17 = try root([.qwen3_1_7B])
        defer {
            try? FileManager.default.removeItem(at: only4B)
            try? FileManager.default.removeItem(at: only17)
        }
        let a = try ModelCatalog(root: only4B).resolveLlm(limitMB: 4096)
        #expect(a.info.id == .qwen3_4B)
        #expect(a.degradedReason == "缺少 1.7B 模型，已改用 4B")
        let b = try ModelCatalog(root: only17).resolveLlm(limitMB: 16384)
        #expect(b.info.id == .qwen3_1_7B)
        #expect(b.degradedReason == "缺少 4B 模型，已改用 1.7B")
    }

    @Test func resolveLlmMissingThrows() throws {
        let r = try root([])
        defer { try? FileManager.default.removeItem(at: r) }
        do { _ = try ModelCatalog(root: r).resolveLlm(limitMB: 4096); Issue.record("应抛错") }
        catch { #expect(error.kind == .modelNotFound) }
    }

    @Test func findLlmSkipsIncomplete() throws {
        let r = try root([.qwen3_1_7B], incomplete: true)
        defer { try? FileManager.default.removeItem(at: r) }
        #expect(ModelCatalog(root: r).findLlm(.qwen3_1_7B) == nil)
        #expect(ModelCatalog(root: r).findLlm(.qwen3_4B) == nil)
    }
}
