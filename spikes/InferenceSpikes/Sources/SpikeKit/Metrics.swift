// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Darwin
import Foundation
import MLX

/// M0 spike 的共用小工具：计时、峰值内存、打印一行 metrics JSON。
public enum Metrics {
    /// 打印一行 `M0-METRICS {...}`，验收脚本用 grep + jq 读取。
    public static func emit(_ values: [String: Double]) {
        let data = try? JSONSerialization.data(withJSONObject: values, options: [.sortedKeys])
        print("M0-METRICS " + (data.flatMap { String(data: $0, encoding: .utf8) } ?? "{}"))
    }

    /// 峰值内存（MB）：取 MLX 统计的 GPU 峰值和进程 phys_footprint 中较大的一个。
    /// Apple Silicon 是统一内存，两者都占用同一份物理内存。
    public static func peakMemoryMB() -> Double {
        let mlxPeak = Double(Memory.peakMemory)
        return max(mlxPeak, Double(physFootprintBytes())) / 1_048_576
    }

    public static func physFootprintBytes() -> UInt64 {
        var info = task_vm_info_data_t()
        var count = mach_msg_type_number_t(MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<natural_t>.size)
        let result = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), $0, &count)
            }
        }
        return result == KERN_SUCCESS ? info.phys_footprint : 0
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
