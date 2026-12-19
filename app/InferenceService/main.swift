// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// 调度者（XPC 服务）：不链接 MLX；按需启动包内的 aw-tts-worker、aw-llm-worker 子进程。

import Dispatch
import Foundation
import os
import AWInference
import AWInferenceProtocol

private let log = Logger(subsystem: "org.audiowright.inference", category: "InferenceService")

final class ServiceDelegate: NSObject, NSXPCListenerDelegate {
    private let endpoint: ServiceEndpoint

    init(endpoint: ServiceEndpoint) {
        self.endpoint = endpoint
    }

    func listener(_ listener: NSXPCListener, shouldAcceptNewConnection connection: NSXPCConnection) -> Bool {
        connection.exportedInterface = NSXPCInterface(with: InferenceServiceXPC.self)
        connection.exportedObject = endpoint
        connection.resume()
        return true
    }
}

/// 找不到 TTS 工作进程时返回 nil：所有请求都回错误。缺 aw-llm-worker 只影响 LLM 请求。
private func makeScheduler() -> Scheduler? {
    guard let worker = Bundle.main.url(forAuxiliaryExecutable: "aw-tts-worker") else {
        log.fault("找不到 aw-tts-worker：\(Bundle.main.bundlePath, privacy: .public)")
        return nil
    }
    let llmWorker = Bundle.main.url(forAuxiliaryExecutable: "aw-llm-worker")
    if llmWorker == nil { log.fault("找不到 aw-llm-worker：\(Bundle.main.bundlePath, privacy: .public)") }
    return Scheduler(launcher: ProcessWorkerLauncher(executable: worker),
                     llmLauncher: llmWorker.map { ProcessWorkerLauncher(executable: $0) })
}

/// 每秒一次：取消超时、压力恢复、空闲回收。
private func startTicking(_ scheduler: Scheduler) -> Task<Void, Never> {
    Task {
        while true {
            do {
                try await Task.sleep(for: .seconds(1))
            } catch {
                return
            }
            await scheduler.tick()
        }
    }
}

private func startMemoryPressureMonitor(_ scheduler: Scheduler) -> any DispatchSourceMemoryPressure {
    let source = DispatchSource.makeMemoryPressureSource(eventMask: [.warning, .critical], queue: .global())
    source.setEventHandler { [weak source] in
        guard let event = source?.data else { return }
        let level: MemoryPressureLevel = event.contains(.critical) ? .critical : .warning
        log.notice("内存压力：\(event.contains(.critical) ? "critical" : "warning", privacy: .public)")
        Task { await scheduler.memoryPressure(level) }
    }
    source.resume()
    return source
}

let scheduler = makeScheduler()
let ticker = scheduler.map(startTicking)
let pressureSource = scheduler.map(startMemoryPressureMonitor)

let delegate = ServiceDelegate(endpoint: ServiceEndpoint(scheduler: scheduler))
let listener = NSXPCListener.service()
listener.delegate = delegate
listener.resume()
