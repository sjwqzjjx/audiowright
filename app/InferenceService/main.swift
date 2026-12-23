// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// 调度者（XPC 服务）：不链接 MLX；按需启动包内的 aw-tts-worker 子进程。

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

/// 找不到工作进程时返回 nil：所有合成请求都回 modelLoadFailed。
private func makeScheduler() -> Scheduler? {
    guard let worker = Bundle.main.url(forAuxiliaryExecutable: "aw-tts-worker") else {
        log.fault("找不到 aw-tts-worker：\(Bundle.main.bundlePath, privacy: .public)")
        return nil
    }
    return Scheduler(launcher: ProcessWorkerLauncher(executable: worker),
                     currentPressure: { MemoryPressureLevel.current() })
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
    let source = DispatchSource.makeMemoryPressureSource(eventMask: [.normal, .warning, .critical], queue: .global())
    source.setEventHandler { [weak source] in
        guard let event = source?.data else { return }
        let level: MemoryPressureLevel
        if event.contains(.critical) { level = .critical }
        else if event.contains(.warning) { level = .warning }
        else if event.contains(.normal) { level = .normal }
        else { return }
        log.notice("内存压力：\(String(describing: level), privacy: .public)")
        Task { await scheduler.memoryPressure(level) }
    }
    source.resume()
    return source
}

// 上次服务异常退出时可能留下生成进程和临时目录，先清掉再接请求，免得预算外还占着内存。
GenerationTools.cleanStale()

let scheduler = makeScheduler()
let ticker = scheduler.map(startTicking)
let pressureSource = scheduler.map(startMemoryPressureMonitor)

let delegate = ServiceDelegate(endpoint: ServiceEndpoint(scheduler: scheduler))
let listener = NSXPCListener.service()
listener.delegate = delegate
listener.resume()
