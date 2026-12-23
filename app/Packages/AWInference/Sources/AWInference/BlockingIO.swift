// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import AWInferenceProtocol

/// 在独立线程上做可能卡住的磁盘读取（外置盘唤醒、掉线时 read 可能一直不返回）。
/// 到时限或任务取消时立即把控制权还给调用方；卡住的线程无法强行中止，读完后结果被丢弃。
public enum BlockingIO {
    public static let timeoutMessage = "模型目录没有响应，请检查外置盘连接后重试。"

    public static func run<Value: Sendable>(
        timeout: Duration = .seconds(10), message: String = timeoutMessage,
        _ work: @escaping @Sendable () throws -> Value
    ) async throws -> Value {
        let once = OneShot<Value>()
        Thread.detachNewThread { once.resume(Result { try work() }) }
        return try await once.value(timeout: timeout, message: message)
    }
}

/// 一次性结果：先到先得，结果可以先于等待到达。取消和超时也走同一个出口。
final class OneShot<Value: Sendable>: @unchecked Sendable {
    private let lock = NSLock()
    private var result: Result<Value, Error>?
    private var continuation: CheckedContinuation<Value, Error>?

    func resume(_ value: Result<Value, Error>) {
        let waiting: CheckedContinuation<Value, Error>? = lock.withLock {
            guard result == nil else { return nil }
            result = value
            defer { continuation = nil }
            return continuation
        }
        waiting?.resume(with: value)
    }

    func value(timeout: Duration, message: String) async throws -> Value {
        let parts = timeout.components
        let seconds = Double(parts.seconds) + Double(parts.attoseconds) / 1e18
        DispatchQueue.global(qos: .utility).asyncAfter(deadline: .now() + seconds) { [weak self] in
            self?.resume(.failure(InferenceError(.serviceUnavailable, message)))
        }
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { waiting in
                let ready: Result<Value, Error>? = lock.withLock {
                    if result == nil { continuation = waiting }
                    return result
                }
                if let ready { waiting.resume(with: ready) }
            }
        } onCancel: {
            resume(.failure(CancellationError()))
        }
    }
}

/// 同一目录同时只扫描一次：盘卡住时，后来的请求等同一次扫描，不会越积越多线程。
final class ModelScanner: @unchecked Sendable {
    private let scan: @Sendable (URL) -> ModelTable
    private let timeout: Duration
    private let lock = NSLock()
    private var waiters: [String: [OneShot<ModelTable>]] = [:]

    init(timeout: Duration, scan: @escaping @Sendable (URL) -> ModelTable) {
        self.timeout = timeout
        self.scan = scan
    }

    /// 必须写明是目录：否则 Foundation 会查磁盘来判断，盘卡住时一起卡住，盘掉线时得到的 URL 也不相等。
    static func url(_ path: String) -> URL { URL(fileURLWithPath: path, isDirectory: true) }

    func table(root: String) async throws(InferenceError) -> ModelTable {
        let once = OneShot<ModelTable>()
        let first = lock.withLock {
            waiters[root, default: []].append(once)
            return waiters[root]?.count == 1
        }
        if first {
            Thread.detachNewThread { [self] in
                let table = scan(Self.url(root))
                let waiting = lock.withLock { waiters.removeValue(forKey: root) ?? [] }
                for item in waiting { item.resume(.success(table)) }
            }
        }
        do {
            return try await once.value(timeout: timeout, message: BlockingIO.timeoutMessage)
        } catch let error as InferenceError {
            throw error
        } catch {
            throw InferenceError(.cancelled, "请求已取消")
        }
    }
}
