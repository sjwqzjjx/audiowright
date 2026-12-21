// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import os
import AWWorkerProtocol

private let log = Logger(subsystem: "org.audiowright.inference", category: "ProcessWorker")

/// 用 Process 启动的工作进程。stdin 发消息，stdout 收帧，stderr 逐行写日志。
public struct ProcessWorkerLauncher: WorkerLauncher {
    private let executable: URL
    private let arguments: [String]
    private let environment: [String: String]?
    private let exitGrace: Duration

    /// exitGrace：进程终止后最多再等多久 stdout EOF，超时就强制发出 exited。
    public init(executable: URL, arguments: [String] = [], environment: [String: String]? = nil,
                exitGrace: Duration = .seconds(2)) {
        self.executable = executable
        self.arguments = arguments
        self.environment = environment
        self.exitGrace = exitGrace
    }

    public func launch() throws -> any WorkerHandle {
        try ProcessWorkerHandle(executable: executable, arguments: arguments, environment: environment,
                                exitGrace: exitGrace)
    }
}

/// 句柄 deinit 时只关闭 stdin 写端（工作进程读到 EOF 自行退出），不 kill。
/// 事件状态放在独立的 State 里，读管道的回调不强引用句柄。
final class ProcessWorkerHandle: WorkerHandle, @unchecked Sendable {
    let events: AsyncStream<WorkerEvent>
    private let state: State
    private let stdinPipe: Pipe
    private let writes = DispatchQueue(label: "org.audiowright.inference.worker.stdin")

    let pid: Int32

    init(executable: URL, arguments: [String], environment: [String: String]?, exitGrace: Duration) throws {
        _ = Self.ignoreSIGPIPE
        let process = Process()
        process.executableURL = executable
        process.arguments = arguments
        if let environment { process.environment = environment }
        let stdin = Pipe(), stdout = Pipe(), stderr = Pipe()
        process.standardInput = stdin
        process.standardOutput = stdout
        process.standardError = stderr

        let (stream, continuation) = AsyncStream<WorkerEvent>.makeStream()
        let state = State(process: process, stdout: stdout.fileHandleForReading, continuation: continuation,
                          exitGrace: exitGrace)
        process.terminationHandler = { [state] finished in
            state.processTerminated(status: finished.terminationStatus)
        }
        stdout.fileHandleForReading.readabilityHandler = { [state] handle in
            let data = handle.availableData
            if data.isEmpty {
                handle.readabilityHandler = nil
                state.stdoutClosed()
            } else {
                state.received(data)
            }
        }
        stderr.fileHandleForReading.readabilityHandler = { [state] handle in
            let data = handle.availableData
            if data.isEmpty { handle.readabilityHandler = nil } else { state.stderrChunk(data) }
        }
        try process.run()
        // 父进程不再需要子进程那一端。
        try? stdin.fileHandleForReading.close()
        try? stdout.fileHandleForWriting.close()
        try? stderr.fileHandleForWriting.close()

        self.pid = process.processIdentifier
        self.events = stream
        self.state = state
        self.stdinPipe = stdin
    }

    deinit {
        try? stdinPipe.fileHandleForWriting.close()
    }

    func send(_ message: SchedulerToWorker) {
        // 卡死的子进程可能不再读取 stdin。每个进程独立顺序写入，不能堵住调度者的超时检查。
        writes.async { [self] in write(message) }
    }

    private func write(_ message: SchedulerToWorker) {
        guard !state.hasExited else { return }
        let data: Data
        do {
            data = try FrameCodec.encode(message)
        } catch {
            log.fault("发给工作进程的消息编码失败，按崩溃处理：\(String(describing: error), privacy: .public)")
            terminate()
            return
        }
        do {
            try stdinPipe.fileHandleForWriting.write(contentsOf: data)
        } catch {
            // 对端已退出（EPIPE）：exited 事件会随后到达，这里只记一笔。
            log.info("写工作进程 stdin 失败：\(String(describing: error), privacy: .public)")
        }
    }

    func terminate() {
        state.kill()
    }

    /// 写已关闭的管道会收到 SIGPIPE，默认会杀掉整个进程；改成让 write 返回 EPIPE。
    private static let ignoreSIGPIPE: Void = { signal(SIGPIPE, SIG_IGN) }()
}

/// 事件汇聚：terminationHandler 和 stdout EOF 都到达后才发 exited。
/// 进程终止后 exitGrace 内 stdout 仍未 EOF（例如孙进程继承了 stdout），强制发出 exited，
/// 否则调度者会一直把这个进程计入内存预算，新请求永久挂起。
private final class State: @unchecked Sendable {
    private let lock = NSLock()
    private var process: Process?
    private let stdout: FileHandle
    private let continuation: AsyncStream<WorkerEvent>.Continuation
    private let exitGrace: Duration
    private var decoder = FrameDecoder()
    private var status: Int32?
    private var stdoutDone = false
    private var parseFailed = false
    private var finished = false
    private var stderrBuffer = Data()

    init(process: Process, stdout: FileHandle, continuation: AsyncStream<WorkerEvent>.Continuation,
         exitGrace: Duration) {
        self.process = process
        self.stdout = stdout
        self.continuation = continuation
        self.exitGrace = exitGrace
    }

    var hasExited: Bool { lock.lock(); defer { lock.unlock() }; return status != nil }

    func received(_ data: Data) {
        lock.lock()
        if parseFailed || finished { lock.unlock(); return }
        let frames: [Frame]
        do {
            frames = try decoder.append(data)
        } catch {
            parseFailed = true
            lock.unlock()
            log.fault("工作进程输出帧非法，按崩溃处理：\(String(describing: error), privacy: .public)")
            kill()
            return
        }
        var failed = false
        for frame in frames {
            do {
                let message = try FrameCodec.decode(WorkerToScheduler.self, from: frame)
                continuation.yield(.message(message, payload: frame.payload))
            } catch {
                log.fault("工作进程消息解析失败，按崩溃处理：\(String(describing: error), privacy: .public)")
                failed = true
                break
            }
        }
        if failed { parseFailed = true }
        lock.unlock()
        if failed { kill() }
    }

    func stdoutClosed() {
        lock.lock(); stdoutDone = true; lock.unlock()
        finishIfReady()
    }

    func processTerminated(status: Int32) {
        lock.lock(); self.status = status; lock.unlock()
        finishIfReady()
        let (seconds, attoseconds) = exitGrace.components
        let nanoseconds = Int(seconds) * 1_000_000_000 + Int(attoseconds / 1_000_000_000)
        DispatchQueue.global().asyncAfter(deadline: .now() + .nanoseconds(nanoseconds)) { [self] in
            forceFinish()
        }
    }

    /// 宽限期已过：不再等 stdout EOF，停止读取并发出 exited。
    private func forceFinish() {
        lock.lock()
        let waiting = !finished && !stdoutDone
        if waiting { stdoutDone = true }
        lock.unlock()
        guard waiting else { return }
        log.error("工作进程已终止但 stdout 未关闭，强制结束（可能有子进程继承了 stdout）")
        stdout.readabilityHandler = nil
        try? stdout.close()
        finishIfReady()
    }

    func kill() {
        lock.lock()
        let target = status == nil ? process : nil
        lock.unlock()
        guard let target, target.isRunning else { return }
        Foundation.kill(target.processIdentifier, SIGKILL)
    }

    func stderrChunk(_ data: Data) {
        lock.lock()
        stderrBuffer.append(data)
        var lines: [String] = []
        while let newline = stderrBuffer.firstIndex(of: 0x0A) {
            lines.append(String(decoding: stderrBuffer[stderrBuffer.startIndex..<newline], as: UTF8.self))
            stderrBuffer = Data(stderrBuffer[(newline + 1)...])
        }
        lock.unlock()
        for line in lines where !line.isEmpty { log.info("worker: \(line, privacy: .public)") }
    }

    private func finishIfReady() {
        lock.lock()
        guard !finished, stdoutDone, let status else { lock.unlock(); return }
        finished = true
        process = nil
        lock.unlock()
        continuation.yield(.exited(status: status))
        continuation.finish()
    }
}
