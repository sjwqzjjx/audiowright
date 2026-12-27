// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWInferenceProtocol
import Foundation

/// 从环境变量与用户设置得出推理服务的配置；规则本身在 InferenceSettings。
enum InferenceConfiguration {
    /// 测试宿主和正式 App 共用一份偏好：测试指定了 AW_MODELS_DIR 时以它为准，不受用户自己的设置影响。
    static func modelsRoot(
        userValue: String?,
        environment: [String: String] = ProcessInfo.processInfo.environment,
        isTestHost: Bool = LaunchOptions.isTestHost
    ) -> String {
        let pinned = isTestHost && environment[InferenceSettings.modelsDirectoryEnvironmentKey]?.isEmpty == false
        return InferenceSettings.modelsRoot(environment: environment, userValue: pinned ? nil : userValue,
                                            applicationSupport: URL.applicationSupportDirectory)
    }

    static func current(
        environment: [String: String] = ProcessInfo.processInfo.environment,
        defaults: UserDefaults = .standard,
        physicalMemoryBytes: UInt64 = ProcessInfo.processInfo.physicalMemory
    ) -> ServiceConfig {
        let userMemory = defaults.object(forKey: InferenceSettings.memoryLimitKey) as? Int
        let userLanes = defaults.object(forKey: InferenceSettings.maxLanesKey) as? Int
        let userModels = defaults.string(forKey: InferenceSettings.modelsDirectoryKey)
        return ServiceConfig(
            modelsRoot: modelsRoot(userValue: userModels, environment: environment),
            memoryLimitMB: InferenceSettings.effectiveMemoryLimitMB(userValue: userMemory, physicalMemoryBytes: physicalMemoryBytes),
            maxLanes: InferenceSettings.effectiveMaxLanes(userValue: userLanes))
    }
}
