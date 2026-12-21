// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// 假的 TTS 工作进程：给调度者的单元测试用，行为见 FakeSynthesizer。
// 环境变量：AW_FAKE_CRASH_ON（文本包含该值时 abort）、AW_FAKE_DELAY_MS（每字延时，默认 1）。

import Foundation
import os
import AWInference

private let log = Logger(subsystem: "org.audiowright.inference", category: "FakeWorker")

let environment = ProcessInfo.processInfo.environment
let delayMS = environment["AW_FAKE_DELAY_MS"].flatMap { Int($0) } ?? 1
let synthesizer = FakeSynthesizer(perCharDelay: .milliseconds(max(0, delayMS)),
                                  crashOn: environment["AW_FAKE_CRASH_ON"])

let loop = WorkerLoop(
    input: FileHandle.standardInput.chunkStream(),
    output: { data in
        do {
            try FileHandle.standardOutput.write(contentsOf: data)
        } catch {
            log.error("写 stdout 失败：\(String(describing: error), privacy: .public)")
        }
    },
    loader: { _, _ in synthesizer })

exit(await loop.run())
