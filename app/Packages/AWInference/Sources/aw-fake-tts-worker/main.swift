// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// 假的 TTS 工作进程：给调度者的单元测试用，行为见 FakeSynthesizer。
// 环境变量：AW_FAKE_CRASH_ON（文本包含该值时 abort）、AW_FAKE_DELAY_MS（每字延时，默认 1）。

import Foundation
import os
import AWInference
import AWInferenceProtocol

private let log = Logger(subsystem: "org.audiowright.inference", category: "FakeWorker")

// 冒充推理服务做一次生成，供“服务被强杀后工具也要退出”的测试使用：--generate <根目录>
if CommandLine.arguments.count == 3, CommandLine.arguments[1] == "--generate" {
    let root = URL(fileURLWithPath: CommandLine.arguments[2])
    let scheduler = Scheduler(launcher: ProcessWorkerLauncher(executable: root))
    _ = await scheduler.configure(ServiceConfig(modelsRoot: root.path, memoryLimitMB: 8192))
    let request = GenerationRequest(mode: .music, prompt: "钢琴", seconds: 10, seed: 42)
    _ = try? await scheduler.generate(request, tools: GenerationTools(directory: root))
    exit(0)
}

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
