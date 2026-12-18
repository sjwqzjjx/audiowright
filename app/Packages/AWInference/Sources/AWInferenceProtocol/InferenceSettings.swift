// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

/// 内存上限与模型目录的取值规则（纯函数，便于测试）。
public enum InferenceSettings {
    public static let memoryLimitKey = "inferenceMemoryLimitMB"
    public static let modelsDirectoryKey = "modelsDirectory"
    public static let minimumMemoryLimitMB = 4096
    public static let modelsDirectoryEnvironmentKey = "AW_MODELS_DIR"

    private static let smallMachineBytes: UInt64 = 8 * 1024 * 1024 * 1024

    /// 物理内存 ≤ 8 GiB 时 4096；否则物理内存的一半，且不低于 4096。
    public static func defaultMemoryLimitMB(physicalMemoryBytes: UInt64) -> Int {
        guard physicalMemoryBytes > smallMachineBytes else { return minimumMemoryLimitMB }
        let halfMB = Int(physicalMemoryBytes / (1024 * 1024) / 2)
        return max(halfMB, minimumMemoryLimitMB)
    }

    public static func effectiveMemoryLimitMB(userValue: Int?, physicalMemoryBytes: UInt64) -> Int {
        guard let userValue else { return defaultMemoryLimitMB(physicalMemoryBytes: physicalMemoryBytes) }
        return max(userValue, minimumMemoryLimitMB)
    }

    /// 顺序：环境变量 AW_MODELS_DIR（空串视为没有）→ 用户设置 → Application Support/Audiowright/models。
    public static func modelsRoot(environment: [String: String], userValue: String?, applicationSupport: URL) -> String {
        if let env = environment[modelsDirectoryEnvironmentKey], !env.isEmpty { return env }
        if let userValue, !userValue.isEmpty { return userValue }
        return applicationSupport.appendingPathComponent("Audiowright/models").path
    }
}
