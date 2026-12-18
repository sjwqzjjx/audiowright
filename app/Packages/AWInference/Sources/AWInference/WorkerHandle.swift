// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import AWWorkerProtocol

/// 工作进程发给调度者的事件。
public enum WorkerEvent: Sendable, Equatable {
    case message(WorkerToScheduler, payload: Data)
    case exited(status: Int32)
}

/// 调度者眼里的一个工作进程。生产里是 MLX 子进程，测试里可以是假的。
public protocol WorkerHandle: AnyObject, Sendable {
    var pid: Int32 { get }
    /// 最后一个事件一定是 .exited，之后流结束。
    var events: AsyncStream<WorkerEvent> { get }
    /// 进程已退出时忽略；编码失败按崩溃处理（结束进程）。
    func send(_ message: SchedulerToWorker)
    /// SIGKILL。
    func terminate()
}

public protocol WorkerLauncher: Sendable {
    func launch() throws -> any WorkerHandle
}
