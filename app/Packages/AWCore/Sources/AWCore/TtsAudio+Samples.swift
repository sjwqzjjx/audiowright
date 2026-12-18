// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

/// `TtsAudio.pcmF32le` 是小端 Float32 字节（Apple Silicon 本身是小端，转换就是内存拷贝）。
extension TtsAudio {
    private static let bytesPerSample = MemoryLayout<Float>.size

    public init(sampleRate: UInt32, modelId: String, floatSamples: [Float]) {
        let bytes = floatSamples.withUnsafeBufferPointer { Data(buffer: $0) }
        self.init(sampleRate: sampleRate, modelId: modelId, pcmF32le: bytes)
    }

    /// 完整采样的个数；末尾不足 4 字节的部分忽略。
    public var sampleCount: Int { pcmF32le.count / Self.bytesPerSample }

    public var floatSamples: [Float] {
        let count = sampleCount
        return [Float](unsafeUninitializedCapacity: count) { buffer, initialized in
            pcmF32le.prefix(count * Self.bytesPerSample).withUnsafeBytes { raw in
                _ = raw.copyBytes(to: buffer)
            }
            initialized = count
        }
    }
}
