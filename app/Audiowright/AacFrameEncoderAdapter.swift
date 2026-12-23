// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

/// 把 `AacEncoder`（AudioToolbox）接到 Rust 导出用的外部编码器 `AacFrameEncoder`。
///
/// Rust 每个输出文件调一次 `begin`（这里新建一个 `AacEncoder`），然后多次 `encode`，最后 `finish`。
/// 调用来自导出的后台线程，同一时间只有一个导出在用；仍然加锁，防止误用时数据竞争。
final class AacFrameEncoderAdapter: AacFrameEncoder, @unchecked Sendable {
    private let lock = NSLock()
    private var encoder: AacEncoder?

    func begin(sampleRate: UInt32, channels: UInt32, bitrateKbps: UInt32) throws -> AacEncoderSetup {
        try lock.withLock {
            let created = try Self.wrap {
                try AacEncoder(sampleRate: Double(sampleRate), channels: Int(channels), bitrateKbps: Int(bitrateKbps))
            }
            encoder = created
            return AacEncoderSetup(audioSpecificConfig: created.audioSpecificConfig,
                                   primingSamples: UInt32(created.primingSamples))
        }
    }

    func encode(pcmF32le: Data) throws -> [Data] {
        try lock.withLock {
            let current = try Self.current(encoder)
            guard pcmF32le.count.isMultiple(of: MemoryLayout<Float>.size * current.channels) else {
                throw EncoderError.Failed(message: "交错 PCM 缺少完整声道帧")
            }
            return try Self.wrap { try current.encode(Self.floats(pcmF32le)) }
        }
    }

    func finish() throws -> [Data] {
        try lock.withLock {
            let current = try Self.current(encoder)
            encoder = nil
            return try Self.wrap { try current.finish() }
        }
    }

    /// 小端 f32 字节 → [Float]（Data 不保证对齐，所以按字节拷贝）。
    static func floats(_ data: Data) -> [Float] {
        let count = data.count / MemoryLayout<Float>.size
        return [Float](unsafeUninitializedCapacity: count) { buffer, initialized in
            _ = data.copyBytes(to: buffer, count: count * MemoryLayout<Float>.size)
            initialized = count
        }
    }

    private static func current(_ encoder: AacEncoder?) throws -> AacEncoder {
        guard let encoder else { throw EncoderError.Failed(message: "编码器还没有 begin") }
        return encoder
    }

    private static func wrap<T>(_ body: () throws -> T) throws -> T {
        do {
            return try body()
        } catch let error as EncoderError {
            throw error
        } catch {
            throw EncoderError.Failed(message: "AAC 编码器出错：\(error)")
        }
    }
}
