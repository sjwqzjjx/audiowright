// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Testing
import AWInferenceProtocol
@testable import AWInference

struct MemoryBudgetTests {
    @Test(arguments: [
        (4096, nil, ModelID.qwen3CustomVoice0_6B, 1),
        (4855, nil, .qwen3CustomVoice0_6B, 1),
        (4856, nil, .qwen3CustomVoice1_7B, 1),
        (8192, nil, .qwen3CustomVoice1_7B, 1),
        (16384, nil, .qwen3CustomVoice1_7B, 2),
        (32768, nil, .qwen3CustomVoice1_7B, 2),
        (100000, nil, .qwen3CustomVoice1_7B, 2),
        (2000, nil, .qwen3CustomVoice0_6B, 1),
        (32768, .qwen3CustomVoice0_6B, .qwen3CustomVoice0_6B, 2),
        (4096, .qwen3CustomVoice1_7B, .qwen3CustomVoice1_7B, 0),
    ] as [(Int, ModelID?, ModelID, Int)])
    func plans(limit: Int, requested: ModelID?, model: ModelID, lanes: Int) {
        #expect(MemoryBudget.plan(limitMB: limit, requested: requested) == LanePlan(modelID: model, lanes: lanes))
    }

    @Test(arguments: [
        (32768, 4, 4), (32768, 1, 1), (32768, 3, 3), (16384, 4, 3), (8192, 4, 1),
        (100000, 9, 4), (32768, 0, 1), (32768, -5, 1),
    ] as [(Int, Int, Int)])
    func maxLanesIsHonoredAndClamped(limit: Int, maxLanes: Int, lanes: Int) {
        #expect(MemoryBudget.lanes(limitMB: limit, for: .qwen3CustomVoice1_7B, maxLanes: maxLanes) == lanes)
        #expect(MemoryBudget.plan(limitMB: limit, requested: nil, maxLanes: maxLanes).lanes == lanes)
    }

    @Test func defaults() {
        #expect(MemoryBudget.defaultMaxLanes == 2)
        #expect(MemoryBudget.hardMaxLanes == 4)
        #expect(MemoryBudget.lanes(limitMB: 32768, for: .qwen3CustomVoice1_7B) == 2)
    }

    @Test func estimates() {
        #expect(MemoryBudget.estimatedPeakMB(.qwen3CustomVoice0_6B) == 3600)
        #expect(MemoryBudget.estimatedPeakMB(.qwen3CustomVoice1_7B) == 4600)
    }
}
