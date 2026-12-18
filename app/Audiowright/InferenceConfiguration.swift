// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWInferenceProtocol
import Foundation

/// 从环境变量与用户设置得出推理服务的配置；规则本身在 InferenceSettings。
enum InferenceConfiguration {
    static func current(
        environment: [String: String] = ProcessInfo.processInfo.environment,
        defaults: UserDefaults = .standard,
        physicalMemoryBytes: UInt64 = ProcessInfo.processInfo.physicalMemory
    ) -> ServiceConfig {
        let userMemory = defaults.object(forKey: InferenceSettings.memoryLimitKey) as? Int
        let userLanes = defaults.object(forKey: InferenceSettings.maxLanesKey) as? Int
        let userModels = defaults.string(forKey: InferenceSettings.modelsDirectoryKey)
        let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent("Library/Application Support")
        return ServiceConfig(
            modelsRoot: InferenceSettings.modelsRoot(environment: environment, userValue: userModels, applicationSupport: support),
            memoryLimitMB: InferenceSettings.effectiveMemoryLimitMB(userValue: userMemory, physicalMemoryBytes: physicalMemoryBytes),
            maxLanes: InferenceSettings.effectiveMaxLanes(userValue: userLanes))
    }
}
