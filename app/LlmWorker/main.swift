// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// aw-llm-worker：本机 LLM 工作进程（Qwen3 + XGrammar 约束解码）。协议与启动顺序同 aw-tts-worker：
// stdin/stdout 走分帧协议，stderr 由调度者转到日志；先把协议通道复制出来，再把 fd 1 指向 stderr。

import Darwin
import Foundation
import os
import MLX
import AWInference

private let log = Logger(subsystem: "org.audiowright.inference", category: "LlmWorker")

/// MLX 缓存上限 512 MB（设计 §5）。
private let cacheLimitBytes = 512 * 1_048_576

private func takeProtocolOutput() -> FileHandle? {
    let fd = dup(STDOUT_FILENO)
    guard fd >= 0 else { return nil }
    let handle = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
    guard dup2(STDERR_FILENO, STDOUT_FILENO) >= 0 else { return nil }
    return handle
}

guard let protocolOut = takeProtocolOutput() else {
    log.fault("准备协议输出失败：errno=\(errno)")
    exit(3)
}
signal(SIGPIPE, SIG_IGN)
Memory.cacheLimit = cacheLimitBytes

let loop = WorkerLoop(
    input: FileHandle.standardInput.chunkStream(),
    output: { [protocolOut] data in
        do {
            try protocolOut.write(contentsOf: data)
        } catch {
            log.error("写协议输出失败：\(String(describing: error), privacy: .public)")
        }
    },
    llmLoader: MLXJsonGenerator.load)

exit(await loop.run())
