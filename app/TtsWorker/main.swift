// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// aw-tts-worker：MLX 工作进程。stdin/stdout 走分帧协议（AWWorkerProtocol），stderr 由调度者转到日志。
// 下面的启动顺序不能调换：上游会 print 到 stdout，必须先把协议通道复制出来，再把 fd 1 指向 stderr。

import Darwin
import Foundation
import os
import MLX
import AWInference

private let log = Logger(subsystem: "org.audiowright.inference", category: "TtsWorker")

/// MLX 缓存上限：缓存只是复用的空闲显存，限到 512 MB 不影响速度。
private let cacheLimitBytes = 512 * 1_048_576

/// 第 1–2 步：dup 出协议通道，再 dup2 把 fd 1 指向 stderr（之后上游的 print 都进 stderr）。
private func takeProtocolOutput() -> FileHandle? {
    let fd = dup(STDOUT_FILENO)
    guard fd >= 0 else { return nil }
    let handle = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
    guard dup2(STDERR_FILENO, STDOUT_FILENO) >= 0 else { return nil }
    return handle
}

/// App 直接启动的一次性处理没有分帧协议，标准输入只用来感知 App 是否还在：读到结尾说明它已退出。
private func exitWhenParentCloses() {
    var info = stat()
    guard fstat(STDIN_FILENO, &info) == 0, info.st_mode & S_IFMT == S_IFIFO else { return }
    Thread.detachNewThread {
        var byte: UInt8 = 0
        while true {
            let count = read(STDIN_FILENO, &byte, 1)
            if count > 0 || (count < 0 && errno == EINTR) { continue }
            _exit(4)
        }
    }
}

guard let protocolOut = takeProtocolOutput() else {
    log.fault("准备协议输出失败：errno=\(errno)")
    exit(3)
}
// 第 3 步：调度者退出后写管道得到 EPIPE 而不是被信号杀掉。
signal(SIGPIPE, SIG_IGN)
// 第 4 步
Memory.cacheLimit = cacheLimitBytes

if CommandLine.arguments.count == 5, CommandLine.arguments[1] == "--reference" {
    exitWhenParentCloses()
    exit(prepareReference(root: URL(fileURLWithPath: CommandLine.arguments[2]),
                          input: URL(fileURLWithPath: CommandLine.arguments[3]),
                          destination: URL(fileURLWithPath: CommandLine.arguments[4])))
}

// 回听进程只加载本地识别模型，和合成进程共用分帧管道。
if CommandLine.arguments.count == 3, CommandLine.arguments[1] == "--readback" {
    exit(await runReadback(directory: URL(fileURLWithPath: CommandLine.arguments[2]), output: protocolOut))
}

// 第 5 步
let loop = WorkerLoop(
    input: FileHandle.standardInput.chunkStream(),
    output: { [protocolOut] data in
        do {
            try protocolOut.write(contentsOf: data)
        } catch {
            log.error("写协议输出失败：\(String(describing: error), privacy: .public)")
        }
    },
    loader: MLXSpeechSynthesizer.load)

exit(await loop.run())
