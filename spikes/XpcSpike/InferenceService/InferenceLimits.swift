// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import MLX

/// 推理服务的内存约束（M1 实测，见 docs/m0-report.md“M1 后续”）。
enum InferenceLimits {
    /// 每生成这么多秒的音频就解码一小块（0.8 秒 = 10 个 token）。
    static let decodeIntervalSeconds = 0.8
    /// MLX 缓存上限：缓存只是复用的空闲显存，限到 512 MB 不影响速度。
    static let cacheLimitBytes = 512 * 1_048_576

    static func apply() {
        Memory.cacheLimit = cacheLimitBytes
    }
}
