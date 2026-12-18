// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Testing
import AWInferenceProtocol
@testable import AWInference

struct MemoryBudgetTests {
    @Test(arguments: [
        (4096, nil, ModelID.qwen3CustomVoice0_6B, 1),
        (4599, nil, .qwen3CustomVoice0_6B, 1),
        (4600, nil, .qwen3CustomVoice1_7B, 1),
        (8192, nil, .qwen3CustomVoice1_7B, 1),
        (16384, nil, .qwen3CustomVoice1_7B, 3),
        (32768, nil, .qwen3CustomVoice1_7B, 4),
        (100000, nil, .qwen3CustomVoice1_7B, 4),
        (2000, nil, .qwen3CustomVoice0_6B, 1),
        (32768, .qwen3CustomVoice0_6B, .qwen3CustomVoice0_6B, 4),
        (4096, .qwen3CustomVoice1_7B, .qwen3CustomVoice1_7B, 1),
    ] as [(Int, ModelID?, ModelID, Int)])
    func plans(limit: Int, requested: ModelID?, model: ModelID, lanes: Int) {
        #expect(MemoryBudget.plan(limitMB: limit, requested: requested) == LanePlan(modelID: model, lanes: lanes))
    }

    @Test func estimates() {
        #expect(MemoryBudget.estimatedPeakMB(.qwen3CustomVoice0_6B) == 3600)
        #expect(MemoryBudget.estimatedPeakMB(.qwen3CustomVoice1_7B) == 4600)
    }
}
