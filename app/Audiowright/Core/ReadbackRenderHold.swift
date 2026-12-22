// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWInferenceProtocol
import Foundation

/// 逐句回听期间暂停 / 恢复渲染的一对回调。回听的识别进程不经推理服务的内存预算，
/// 低内存档上和 TTS 工作进程同时驻留会引发内存压力，所以回听前先停住合成。
struct ReadbackRenderHold {
    let begin: @MainActor () async -> Void
    let end: @MainActor () -> Void
}

/// 回听是否需要暂停渲染：只在低内存档（8 GB 机器或内存上限为最低档）上暂停，高内存档维持现状。
enum ReadbackMemoryPolicy {
    static let smallMachineBytes: UInt64 = 8 * 1024 * 1024 * 1024
    static let notice = "为避免内存不足，回听期间暂停合成，结束后自动继续。"

    static func pausesRendering(memoryLimitMB: Int, physicalMemoryBytes: UInt64) -> Bool {
        physicalMemoryBytes <= smallMachineBytes || memoryLimitMB <= InferenceSettings.minimumMemoryLimitMB
    }

    /// 按当前设置判断。
    static func pausesRendering() -> Bool {
        pausesRendering(memoryLimitMB: InferenceConfiguration.current().memoryLimitMB,
                        physicalMemoryBytes: ProcessInfo.processInfo.physicalMemory)
    }
}
