// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWInferenceProtocol
import Foundation
import os

private let log = Logger(subsystem: "org.audiowright.inference", category: "InferenceClient")

/// App 侧的推理服务客户端。
///
/// - 连接懒创建，建好后先 configure；被中断（服务崩溃）或失效后，下次调用重建/重新 configure。
/// - synthesize / completeJSON 遇到连接错误重试一次，仍失败则抛 serviceUnavailable；服务端报的错误（含 cancelled）不重试。
/// - Swift 任务被取消时调用服务的 cancel(requestID:)。
final class InferenceClient: @unchecked Sendable {
    private struct ConnectionLost: Error, @unchecked Sendable {
        let detail: String
        /// 出错的那条连接：重建时只作废它，不碰别的请求已经换上的新连接
        let connection: NSXPCConnection
    }

    private let config: @Sendable () -> ServiceConfig
    private let makeConnection: @Sendable () -> NSXPCConnection
    private let lock = NSLock()
    private var connection: NSXPCConnection?
    private var configuredConnection: NSXPCConnection?
    private var retries = 0

    /// 因连接错误而重试的累计次数（测试和诊断用）。
    var retryCount: Int {
        lock.lock()
        defer { lock.unlock() }
        return retries
    }

    /// makeConnection 默认连真实服务；测试可换成连进程内假服务的连接。
    init(
        config: @escaping @Sendable () -> ServiceConfig = { InferenceConfiguration.current() },
        makeConnection: @escaping @Sendable () -> NSXPCConnection = {
            NSXPCConnection(serviceName: InferenceServiceInfo.serviceName)
        }
    ) {
        self.config = config
        self.makeConnection = makeConnection
    }

    deinit {
        connection?.invalidate()
    }

    func synthesize(_ request: SynthesisRequest) async throws(InferenceError) -> SynthesisOutput {
        let payload = try Self.encode(request)
        return try await perform(id: request.id) { service, done in
            service.synthesize(payload) { pcm, metadata, error in
                done(Self.decodeOutput(pcm: pcm, metadata: metadata, error: error))
            }
        }
    }

    /// 本机 LLM 的一次 JSON 约束生成；连接、重试、取消规则与 synthesize 相同。
    func completeJSON(_ request: LlmRequest) async throws(InferenceError) -> LlmOutput {
        let payload = try Self.encode(request)
        return try await perform(id: request.id) { service, done in
            service.completeJSON(payload) { text, metadata, error in
                done(Self.decodeLlmOutput(text: text, metadata: metadata, error: error))
            }
        }
    }

    func status() async throws(InferenceError) -> ServiceStatus {
        try await query(configureFirst: true) { service, reply in service.status(reply: reply) }
    }

    /// 把当前配置重新发给服务（设置改变后调用），返回新状态。
    func reconfigure() async throws(InferenceError) -> ServiceStatus {
        let payload = encodedConfig()
        let status: ServiceStatus = try await query(configureFirst: false) { service, reply in
            service.configure(payload, reply: reply)
        }
        markConfigured(currentConnection())
        return status
    }

    // MARK: - 一次带 id 的请求（合成或 LLM）

    private typealias Invoke<Output> = @Sendable (
        InferenceServiceXPC, @escaping @Sendable (Result<Output, Error>) -> Void
    ) -> Void

    private static func encode<T: Encodable>(_ request: T) throws(InferenceError) -> Data {
        do {
            return try JSONEncoder().encode(request)
        } catch {
            throw InferenceError(.invalidRequest, "请求无法编码：\(error)")
        }
    }

    /// 任务被取消时给服务发 cancel；连接错误重试一次，仍失败抛 serviceUnavailable；服务端错误原样抛出。
    private func perform<Output: Sendable>(id: String, _ invoke: @escaping Invoke<Output>) async throws(InferenceError) -> Output {
        do {
            return try await withTaskCancellationHandler {
                try await attempt(id: id, invoke)
            } onCancel: {
                self.sendCancel(id)
            }
        } catch let error as InferenceError {
            throw error
        } catch {
            throw InferenceError(.serviceUnavailable, "推理服务连接失败：\(error)")
        }
    }

    private func attempt<Output: Sendable>(id: String, _ invoke: @escaping Invoke<Output>) async throws -> Output {
        do {
            return try await callOnce(id: id, invoke)
        } catch let lost as ConnectionLost {
            if Task.isCancelled { throw InferenceError(.cancelled, "已取消") }
            log.notice("连接错误，重试一次：\(lost.detail, privacy: .public)")
            lock.withLock { retries += 1 }
            resetConnection(lost.connection)
            do {
                return try await callOnce(id: id, invoke)
            } catch let again as ConnectionLost {
                throw InferenceError(.serviceUnavailable, "推理服务连接失败：\(again.detail)")
            }
        }
    }

    private func callOnce<Output: Sendable>(id: String, _ invoke: @escaping Invoke<Output>) async throws -> Output {
        try Self.throwIfCancelled()
        let conn = currentConnection()
        try await ensureConfigured(conn)
        // 取消可能发生在 configure 期间：此时 cancel 到服务会早于请求，被当作未知 id 忽略，所以发送前必须再查
        try Self.throwIfCancelled()
        return try await withCheckedThrowingContinuation { continuation in
            let once = ResumeOnce(continuation)
            guard let service = remote(conn, once) else { return }
            invoke(service) { once.resume(with: $0) }
            // 取消处理器可能在请求送达前就跑过了（那时 cancel 会被服务忽略），发出后再查一次并补发
            if Task.isCancelled { service.cancel(requestID: id) }
        }
    }

    private static func throwIfCancelled() throws {
        if Task.isCancelled { throw InferenceError(.cancelled, "已取消") }
    }

    /// fallback：服务返回的错误数据解析不了时用的 kind（合成 synthesisFailed、LLM generationFailed）。
    private static func decodeError(_ error: Data, fallback: InferenceError.Kind) -> InferenceError {
        (try? JSONDecoder().decode(InferenceError.self, from: error))
            ?? InferenceError(fallback, "无法解析服务返回的错误")
    }

    private static func decodeLlmOutput(text: Data?, metadata: Data?, error: Data?) -> Result<LlmOutput, Error> {
        if let error { return .failure(decodeError(error, fallback: .generationFailed)) }
        guard let text, let metadata, let meta = try? JSONDecoder().decode(LlmMetadata.self, from: metadata) else {
            return .failure(InferenceError(.generationFailed, "服务返回的数据不完整"))
        }
        return .success(LlmOutput(text: String(decoding: text, as: UTF8.self), metadata: meta))
    }

    private static func decodeOutput(pcm: Data?, metadata: Data?, error: Data?) -> Result<SynthesisOutput, Error> {
        if let error { return .failure(decodeError(error, fallback: .synthesisFailed)) }
        guard let pcm, let metadata, let meta = try? JSONDecoder().decode(SynthesisMetadata.self, from: metadata) else {
            return .failure(InferenceError(.synthesisFailed, "服务返回的数据不完整"))
        }
        return .success(SynthesisOutput(pcm: pcm, metadata: meta))
    }

    private func sendCancel(_ id: String) {
        lock.lock()
        let conn = connection
        lock.unlock()
        guard let conn else { return }
        let proxy = conn.remoteObjectProxyWithErrorHandler { error in
            log.notice("取消请求时连接出错：\(String(describing: error), privacy: .public)")
        }
        (proxy as? InferenceServiceXPC)?.cancel(requestID: id)
    }

    // MARK: - 连接与配置

    /// 一次返回 JSON 状态的调用：连接错误统一变成 serviceUnavailable（不重试）。
    private func query(
        configureFirst: Bool,
        _ send: @escaping (InferenceServiceXPC, @escaping (Data) -> Void) -> Void
    ) async throws(InferenceError) -> ServiceStatus {
        do {
            let conn = currentConnection()
            if configureFirst { try await ensureConfigured(conn) }
            let data: Data = try await withCheckedThrowingContinuation { continuation in
                let once = ResumeOnce(continuation)
                guard let service = remote(conn, once) else { return }
                send(service) { once.resume(returning: $0) }
            }
            return try JSONDecoder().decode(ServiceStatus.self, from: data)
        } catch let lost as ConnectionLost {
            resetConnection(lost.connection)
            throw InferenceError(.serviceUnavailable, "推理服务连接失败：\(lost.detail)")
        } catch {
            throw InferenceError(.serviceUnavailable, "推理服务返回无法解析：\(error)")
        }
    }

    private func ensureConfigured(_ conn: NSXPCConnection) async throws {
        if lock.withLock({ configuredConnection === conn }) { return }
        let payload = encodedConfig()
        let _: Data = try await withCheckedThrowingContinuation { continuation in
            let once = ResumeOnce(continuation)
            self.remote(conn, once)?.configure(payload) { once.resume(returning: $0) }
        }
        markConfigured(conn)
    }

    private func encodedConfig() -> Data {
        // ServiceConfig 只含字符串和整数，编码不会失败
        (try? JSONEncoder().encode(config())) ?? Data()
    }

    private func markConfigured(_ conn: NSXPCConnection) {
        lock.lock()
        if connection === conn { configuredConnection = conn }
        lock.unlock()
    }

    /// 取远端代理；连接出错时让 once 以 ConnectionLost 结束。
    private func remote<T>(_ conn: NSXPCConnection, _ once: ResumeOnce<T>) -> InferenceServiceXPC? {
        let proxy = conn.remoteObjectProxyWithErrorHandler { error in
            once.resume(throwing: ConnectionLost(detail: "\(error)", connection: conn))
        }
        guard let service = proxy as? InferenceServiceXPC else {
            once.resume(throwing: ConnectionLost(detail: "远端对象类型不对", connection: conn))
            return nil
        }
        return service
    }

    /// 取（必要时新建）当前连接。非 private 仅为单元测试。
    func currentConnection() -> NSXPCConnection {
        lock.lock()
        defer { lock.unlock() }
        if let connection { return connection }
        let conn = makeConnection()
        conn.remoteObjectInterface = NSXPCInterface(with: InferenceServiceXPC.self)
        // 中断（服务崩溃）：连接仍可用，launchd 会重新拉起，但新进程要重新 configure
        conn.interruptionHandler = { [weak self, weak conn] in
            guard let self, let conn else { return }
            self.lock.lock()
            if self.configuredConnection === conn { self.configuredConnection = nil }
            self.lock.unlock()
        }
        // 失效后不能再用，下次调用新建
        conn.invalidationHandler = { [weak self, weak conn] in
            guard let self, let conn else { return }
            self.lock.lock()
            if self.connection === conn { self.connection = nil }
            if self.configuredConnection === conn { self.configuredConnection = nil }
            self.lock.unlock()
        }
        conn.resume()
        connection = conn
        return conn
    }

    /// 只作废出错的那条连接：当前连接已被别的请求换成新的时不动它。非 private 仅为单元测试。
    func resetConnection(_ failed: NSXPCConnection) {
        lock.lock()
        if connection === failed {
            connection = nil
            configuredConnection = nil
        }
        lock.unlock()
        failed.invalidate()
    }
}

/// 保证 continuation 只恢复一次（XPC 回调可能来自不同线程，错误回调与 reply 也可能都触发）。
private final class ResumeOnce<T: Sendable>: @unchecked Sendable {
    private let lock = NSLock()
    private var continuation: CheckedContinuation<T, Error>?

    init(_ continuation: CheckedContinuation<T, Error>) {
        self.continuation = continuation
    }

    func resume(returning value: T) { take()?.resume(returning: value) }
    func resume(throwing error: Error) { take()?.resume(throwing: error) }
    func resume(with result: Result<T, Error>) { take()?.resume(with: result) }

    private func take() -> CheckedContinuation<T, Error>? {
        lock.lock()
        defer { lock.unlock() }
        let c = continuation
        continuation = nil
        return c
    }
}
