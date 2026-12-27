// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import Testing
@testable import AWInferenceProtocol

struct InferenceSettingsTests {
    private let gib: UInt64 = 1024 * 1024 * 1024

    @Test func defaultMemoryLimit() {
        #expect(InferenceSettings.defaultMemoryLimitMB(physicalMemoryBytes: 8 * gib) == 4096)
        #expect(InferenceSettings.defaultMemoryLimitMB(physicalMemoryBytes: 16 * gib) == 8192)
        #expect(InferenceSettings.defaultMemoryLimitMB(physicalMemoryBytes: 64 * gib) == 32768)
        #expect(InferenceSettings.defaultMemoryLimitMB(physicalMemoryBytes: 4 * gib) == 4096)
    }

    @Test func effectiveMemoryLimit() {
        #expect(InferenceSettings.effectiveMemoryLimitMB(userValue: 2000, physicalMemoryBytes: 64 * gib) == 4096)
        #expect(InferenceSettings.effectiveMemoryLimitMB(userValue: 12000, physicalMemoryBytes: 64 * gib) == 12000)
        #expect(InferenceSettings.effectiveMemoryLimitMB(userValue: nil, physicalMemoryBytes: 16 * gib) == 8192)
    }

    @Test func effectiveMaxLanes() {
        #expect(InferenceSettings.maxLanesKey == "inferenceMaxLanes")
        #expect(InferenceSettings.effectiveMaxLanes(userValue: nil) == 2)
        #expect(InferenceSettings.effectiveMaxLanes(userValue: 1) == 1)
        #expect(InferenceSettings.effectiveMaxLanes(userValue: 4) == 4)
        #expect(InferenceSettings.effectiveMaxLanes(userValue: 0) == 1)
        #expect(InferenceSettings.effectiveMaxLanes(userValue: -3) == 1)
        #expect(InferenceSettings.effectiveMaxLanes(userValue: 9) == 4)
    }

    @Test func serviceConfigDecodesLegacyJSONWithDefaultLanes() throws {
        let legacy = Data(#"{"modelsRoot":"/m","memoryLimitMB":8192}"#.utf8)
        let config = try JSONDecoder().decode(ServiceConfig.self, from: legacy)
        #expect(config.maxLanes == 2)
        let full = try JSONDecoder().decode(ServiceConfig.self, from: Data(#"{"modelsRoot":"/m","memoryLimitMB":8192,"maxLanes":4}"#.utf8))
        #expect(full.maxLanes == 4)
        let round = try JSONDecoder().decode(ServiceConfig.self, from: JSONEncoder().encode(ServiceConfig(modelsRoot: "/m", memoryLimitMB: 1, maxLanes: 3)))
        #expect(round.maxLanes == 3)
    }

    @Test func modelsRootPrecedence() {
        let support = URL(fileURLWithPath: "/tmp/appsupport")
        #expect(InferenceSettings.modelsRoot(environment: ["AW_MODELS_DIR": "/env"], userValue: "/user", applicationSupport: support) == "/user")
        #expect(InferenceSettings.modelsRoot(environment: ["AW_MODELS_DIR": "/env"], userValue: nil, applicationSupport: support) == "/env")
        #expect(InferenceSettings.modelsRoot(environment: ["AW_MODELS_DIR": "/env"], userValue: "", applicationSupport: support) == "/env")
        #expect(InferenceSettings.modelsRoot(environment: ["AW_MODELS_DIR": ""], userValue: "/user", applicationSupport: support) == "/user")
        #expect(InferenceSettings.modelsRoot(environment: [:], userValue: nil, applicationSupport: support) == "/tmp/appsupport/Audiowright/models")
    }
}
