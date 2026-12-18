// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Darwin
import Foundation
import MLX

/// M0 spike 的共用小工具：计时、峰值内存、打印一行 metrics JSON。
public enum Metrics {
    /// 打印一行 `M0-METRICS {...}`，验收脚本用 grep + jq 读取。
    /// 自动附上内存的三个口径，避免各 spike 各写各的：
    /// - `peak_memory_mb`：进程 phys_footprint 的历史峰值（统一内存下包含 Metal 分配和 MLX 缓存，和 `/usr/bin/time -l` 的 peak memory footprint 同一口径）
    /// - `mlx_active_peak_mb`：MLX 活跃张量的峰值（不含缓存）
    /// - `mlx_cache_limit_mb`：本次运行设置的 MLX 缓存上限（0 表示没设）
    public static func emit(_ values: [String: Double]) {
        var all = values
        all["peak_memory_mb"] = peakMemoryMB()
        all["mlx_active_peak_mb"] = Double(Memory.peakMemory) / 1_048_576
        all["mlx_cache_limit_mb"] = Double(cacheLimitMB)
        let data = try? JSONSerialization.data(withJSONObject: all, options: [.sortedKeys])
        print("M0-METRICS " + (data.flatMap { String(data: $0, encoding: .utf8) } ?? "{}"))
    }

    /// 进程 phys_footprint 的历史峰值（MB）。
    public static func peakMemoryMB() -> Double {
        Double(vmInfo()?.ledger_phys_footprint_peak ?? 0) / 1_048_576
    }

    nonisolated(unsafe) private static var cacheLimitMB = 0

    /// 读 `--cache-limit-mb`，设置 MLX 缓存上限。每个 spike 启动时调用一次。
    public static func applyCacheLimit(_ args: Args) {
        guard let raw = args["cache-limit-mb"] else { return }
        guard let mb = Int(raw), mb >= 0 else { fail("--cache-limit-mb 要是非负整数：\(raw)") }
        cacheLimitMB = mb
        Memory.cacheLimit = mb * 1_048_576
    }

    public static func physFootprintBytes() -> UInt64 {
        vmInfo()?.phys_footprint ?? 0
    }

    private static func vmInfo() -> task_vm_info_data_t? {
        var info = task_vm_info_data_t()
        var count = mach_msg_type_number_t(MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<natural_t>.size)
        let result = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), $0, &count)
            }
        }
        return result == KERN_SUCCESS ? info : nil
    }
}

public struct Stopwatch {
    private let start = ContinuousClock.now
    public init() {}
    public var seconds: Double {
        let d = ContinuousClock.now - start
        return Double(d.components.seconds) + Double(d.components.attoseconds) / 1e18
    }
}

/// 命令行参数：`--key value` 形式。
public struct Args: Sendable {
    private let values: [String: String]

    public init(_ argv: [String] = CommandLine.arguments) {
        var v: [String: String] = [:]
        var i = 1
        while i < argv.count {
            if argv[i].hasPrefix("--"), i + 1 < argv.count {
                v[String(argv[i].dropFirst(2))] = argv[i + 1]
                i += 2
            } else {
                i += 1
            }
        }
        values = v
    }

    public func require(_ key: String) -> String {
        guard let value = values[key] else { fail("缺少参数 --\(key)") }
        return value
    }

    public subscript(_ key: String) -> String? { values[key] }
}

public func fail(_ message: String) -> Never {
    FileHandle.standardError.write(Data(("错误：" + message + "\n").utf8))
    exit(1)
}

/// 测试句：`scripts/fixtures/tts-sentences.json` 的一项。
public struct Sentence: Codable, Sendable {
    public let id: String
    public let lang: String
    public let text: String
    public let voice: String?
}

public func loadSentences(_ path: String) -> [Sentence] {
    guard let data = FileManager.default.contents(atPath: path) else { fail("读不到 \(path)") }
    do {
        return try JSONDecoder().decode([Sentence].self, from: data)
    } catch {
        fail("解析 \(path) 失败：\(error)")
    }
}
