// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

/// 内存上限与模型目录的取值规则（纯函数，便于测试）。
public enum InferenceSettings {
    public static let memoryLimitKey = "inferenceMemoryLimitMB"
    public static let modelsDirectoryKey = "modelsDirectory"
    public static let maxLanesKey = "inferenceMaxLanes"
    public static let minimumMemoryLimitMB = 4096
    /// 通道数的默认值与硬上限（1.7B 实测：2 通道拿到 4 通道约 87% 吞吐，内存只要一半）。
    public static let defaultMaxLanes = 2
    public static let hardMaxLanes = 4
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

    /// 用户设置的最大通道数：未设置为默认 2，其余夹在 1...4。
    public static func effectiveMaxLanes(userValue: Int?) -> Int {
        guard let userValue else { return defaultMaxLanes }
        return min(max(userValue, 1), hardMaxLanes)
    }

    /// 顺序：用户设置 → 环境变量 AW_MODELS_DIR → Application Support/Audiowright/models。空串视为没有。
    /// 环境变量只当默认值：用户在设置里选过的目录必须生效。
    public static func modelsRoot(environment: [String: String], userValue: String?, applicationSupport: URL) -> String {
        if let userValue, !userValue.isEmpty { return userValue }
        if let env = environment[modelsDirectoryEnvironmentKey], !env.isEmpty { return env }
        return applicationSupport.appendingPathComponent("Audiowright/models").path
    }
}
