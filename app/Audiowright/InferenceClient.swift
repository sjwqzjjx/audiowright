// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWInferenceProtocol
import Foundation
import os

private let log = Logger(subsystem: "org.audiowright.inference", category: "InferenceClient")

/// App 侧的推理服务客户端。
///
/// - 连接懒创建，建好后先 configure；被中断（服务崩溃）或失效后，下次调用重建/重新 configure。
/// - synthesize 遇到连接错误重试一次，仍失败则抛 serviceUnavailable；服务端报的错误（含 cancelled）不重试。
/// - Swift 任务被取消时立即返回，同时通知服务 cancel(requestID:)；服务仍等进程真正停下才归还内存。
/// - 服务一直不回复（例如外置盘卡住）按 serviceUnavailable 上报，渲染器会停下等待而不是把句子标失败。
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
    private let controlTimeout: TimeInterval
    private let generationTimeout: TimeInterval
    private let synthesisTimeout: TimeInterval?

    /// 因连接错误而重试的累计次数（测试和诊断用）。
    var retryCount: Int {
        lock.lock()
        defer { lock.unlock() }
        return retries
    }

    /// makeConnection 默认连真实服务；测试可换成连进程内假服务的连接。
    init(
        controlTimeout: TimeInterval = 15,
        generationTimeout: TimeInterval = 270,
        synthesisTimeout: TimeInterval? = nil,
        config: @escaping @Sendable () -> ServiceConfig = { InferenceConfiguration.current() },
        makeConnection: @escaping @Sendable () -> NSXPCConnection = {
            NSXPCConnection(serviceName: InferenceServiceInfo.serviceName)
        }
    ) {
        self.controlTimeout = controlTimeout
        self.generationTimeout = generationTimeout
        self.synthesisTimeout = synthesisTimeout
        self.config = config
        self.makeConnection = makeConnection
    }

    deinit {
        connection?.invalidate()
    }

    func synthesize(_ request: SynthesisRequest) async throws(InferenceError) -> SynthesisOutput {
        do {
            return try await attempt(request)
        } catch let error as InferenceError {
            throw error
        } catch {
            throw InferenceError(.serviceUnavailable, "推理服务连接失败：\(error)")
        }
    }

    /// 可选生成只执行一次。连接中断后由用户明确决定是否重新生成。
    func generate(_ request: GenerationRequest) async throws(InferenceError) -> GeneratedAudio {
        try request.validate()
        let id = request.id.uuidString
        do {
            try Self.throwIfCancelled()
            let conn = currentConnection()
            try await ensureConfigured(conn)
            let payload = try JSONEncoder().encode(request)
            // 进程内的 240 秒限时从模型解析后开始，这里同时覆盖外置盘读取和 XPC 等待。
            return try await call(conn, timeout: generationTimeout, onTimeout: Self.generationTimedOut, id: id) { service, once in
                service.generate(payload) { wav, metadata, error in
                    if let error, let failure = try? JSONDecoder().decode(InferenceError.self, from: error) {
                        once.resume(throwing: failure)
                    } else if error == nil, let wav, let metadata,
                              let info = try? JSONDecoder().decode(GenerationMetadata.self, from: metadata) {
                        once.resume(returning: GeneratedAudio(wav: wav, metadata: info))
                    } else {
                        once.resume(throwing: InferenceError(.synthesisFailed, "生成结果不完整"))
                    }
                }
            }
        } catch let lost as ConnectionLost {
            resetConnection(lost.connection)
            if Task.isCancelled { throw InferenceError(.cancelled, "已取消") }
            throw InferenceError(.serviceUnavailable, "本机生成连接中断，请重试。")
        } catch let error as InferenceError {
            throw error
        } catch {
            throw InferenceError(.serviceUnavailable, "无法启动本机生成。")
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

    /// 请服务结束空闲的 TTS 工作进程（不影响在忙的，之后的请求会重新拉起），返回卸载的个数。
    /// 低内存档逐句回听前调用，给识别模型腾内存。
    func unloadIdleWorkers() async throws(InferenceError) -> Int {
        try await control { conn in
            try await self.call(conn, timeout: self.controlTimeout) { service, once in
                service.unloadIdleWorkers { once.resume(returning: $0) }
            }
        }
    }

    /// App 自己启动录音处理、语音识别进程前先占住内存预算；应答时空闲的 TTS 进程已退出。
    /// 用同一个 id 调 `releaseMemory` 归还。取消或超时也会归还。
    func holdMemory(id: String, peakMB: Int) async throws(InferenceError) {
        do throws(InferenceError) {
            let failure: Data? = try await control { conn in
                try await self.ensureConfigured(conn)
                return try await self.call(conn, timeout: self.controlTimeout) { service, once in
                    service.holdMemory(requestID: id, peakMB: peakMB) { once.resume(returning: $0) }
                }
            }
            if let failure {
                throw (try? JSONDecoder().decode(InferenceError.self, from: failure))
                    ?? InferenceError(.serviceUnavailable, "无法为录音处理预留内存。")
            }
        } catch {
            releaseMemory(id: id)
            throw error
        }
    }

    func releaseMemory(id: String) { notify { $0.releaseMemory(requestID: id) } }

    /// 控制类调用的公共错误处理：连接中断不重试，统一报服务不可用。
    private func control<T: Sendable>(
        _ body: @escaping (NSXPCConnection) async throws -> T
    ) async throws(InferenceError) -> T {
        do {
            return try await body(currentConnection())
        } catch let lost as ConnectionLost {
            resetConnection(lost.connection)
            throw InferenceError(.serviceUnavailable, "推理服务连接失败：\(lost.detail)")
        } catch let error as InferenceError {
            throw error
        } catch {
            throw InferenceError(.serviceUnavailable, "推理服务连接失败：\(error)")
        }
    }

    // MARK: - 合成

    private func attempt(_ request: SynthesisRequest) async throws -> SynthesisOutput {
        do {
            return try await callOnce(request)
        } catch let lost as ConnectionLost {
            if Task.isCancelled { throw InferenceError(.cancelled, "已取消") }
            log.notice("推理连接中断，重试一次")
            lock.withLock { retries += 1 }
            resetConnection(lost.connection)
            do {
                return try await callOnce(request)
            } catch let again as ConnectionLost {
                throw InferenceError(.serviceUnavailable, "推理服务连接失败：\(again.detail)")
            }
        }
    }

    private func callOnce(_ request: SynthesisRequest) async throws -> SynthesisOutput {
        try Self.throwIfCancelled()
        let conn = currentConnection()
        try await ensureConfigured(conn)
        let payload = try JSONEncoder().encode(request)
        let timeout = synthesisTimeout ?? (request.foreground ? Self.foregroundLimit : Self.backgroundLimit)
        return try await call(conn, timeout: timeout, onTimeout: Self.unresponsive, id: request.id) { service, once in
            service.synthesize(payload) { pcm, metadata, error in
                once.resume(with: Self.decodeOutput(pcm: pcm, metadata: metadata, error: error))
            }
        }
    }

    /// 一句从发出到返回的总时限，含排队和加载模型。每次合成的卡住检测在推理服务里，
    /// 这里只兜住服务本身不再回复的情况，所以放得很宽。
    private static let foregroundLimit: TimeInterval = 900
    private static let backgroundLimit: TimeInterval = 1800
    private static let unresponsive = InferenceError(.serviceUnavailable, "本机推理服务没有响应，请检查模型目录和外置盘连接后重试。")
    private static let generationTimedOut = InferenceError(.timedOut, "本机生成超时，请检查模型目录和外置盘连接后重试。")

    /// 发一次 XPC 调用。取消、超时、断线和正常应答先到先得；带 id 的请求在取消和超时时通知服务停下。
    private func call<T: Sendable>(
        _ conn: NSXPCConnection, timeout: TimeInterval, onTimeout: InferenceError = InferenceClient.unresponsive,
        id: String? = nil, _ send: (InferenceServiceXPC, ResumeOnce<T>) -> Void
    ) async throws -> T {
        let once = ResumeOnce<T>()
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                // 取消可能先到（例如正在 configure）：这时不能再发出请求
                guard once.attach(continuation), let service = remote(conn, once) else { return }
                once.expire(after: timeout, error: onTimeout) { [weak self] in
                    if let id { self?.sendCancel(id) }
                }
                send(service, once)
                // 取消处理器可能在请求送达前就跑过了（那时 cancel 会被服务忽略），发出后再查一次并补发
                if let id, once.isCancelled { service.cancel(requestID: id) }
            }
        } onCancel: {
            once.cancel()
            if let id { sendCancel(id) }
        }
    }

    private static func throwIfCancelled() throws {
        if Task.isCancelled { throw InferenceError(.cancelled, "已取消") }
    }

    private static func decodeOutput(pcm: Data?, metadata: Data?, error: Data?) -> Result<SynthesisOutput, Error> {
        if let error {
            let decoded = (try? JSONDecoder().decode(InferenceError.self, from: error))
                ?? InferenceError(.synthesisFailed, "无法解析服务返回的错误")
            return .failure(decoded)
        }
        guard let pcm, let metadata, let meta = try? JSONDecoder().decode(SynthesisMetadata.self, from: metadata) else {
            return .failure(InferenceError(.synthesisFailed, "服务返回的数据不完整"))
        }
        return .success(SynthesisOutput(pcm: pcm, metadata: meta))
    }

    private func sendCancel(_ id: String) { notify { $0.cancel(requestID: id) } }

    /// 不需要应答的通知。没有连接就没有可通知的服务。
    private func notify(_ send: (InferenceServiceXPC) -> Void) {
        guard let conn = lock.withLock({ connection }) else { return }
        let proxy = conn.remoteObjectProxyWithErrorHandler { _ in
            log.notice("通知推理服务时连接中断")
        }
        (proxy as? InferenceServiceXPC).map(send)
    }

    // MARK: - 连接与配置

    /// 一次返回 JSON 状态的调用：连接错误统一变成 serviceUnavailable（不重试）。
    private func query(
        configureFirst: Bool,
        _ send: @escaping (InferenceServiceXPC, @escaping (Data) -> Void) -> Void
    ) async throws(InferenceError) -> ServiceStatus {
        let data: Data = try await control { conn in
            if configureFirst { try await self.ensureConfigured(conn) }
            return try await self.call(conn, timeout: self.controlTimeout) { service, once in
                send(service) { once.resume(returning: $0) }
            }
        }
        do {
            return try JSONDecoder().decode(ServiceStatus.self, from: data)
        } catch {
            throw InferenceError(.serviceUnavailable, "推理服务返回无法解析：\(error)")
        }
    }

    private func ensureConfigured(_ conn: NSXPCConnection) async throws {
        if lock.withLock({ configuredConnection === conn }) { return }
        let payload = encodedConfig()
        let _: Data = try await call(conn, timeout: controlTimeout) { service, once in
            service.configure(payload) { once.resume(returning: $0) }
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
/// 取消可以先于 continuation 到达。
private final class ResumeOnce<T: Sendable>: @unchecked Sendable {
    private let lock = NSLock()
    private var continuation: CheckedContinuation<T, Error>?
    private var cancelled = false
    private static var cancellation: InferenceError { InferenceError(.cancelled, "已取消") }

    var isCancelled: Bool { lock.withLock { cancelled } }

    /// 已取消时直接结束并返回 false。
    func attach(_ value: CheckedContinuation<T, Error>) -> Bool {
        let accepted = lock.withLock {
            if !cancelled { continuation = value }
            return !cancelled
        }
        if !accepted { value.resume(throwing: Self.cancellation) }
        return accepted
    }

    func cancel() {
        lock.withLock { cancelled = true }
        take()?.resume(throwing: Self.cancellation)
    }

    func resume(returning value: T) { take()?.resume(returning: value) }
    func resume(throwing error: Error) { take()?.resume(throwing: error) }
    func resume(with result: Result<T, Error>) { take()?.resume(with: result) }

    /// 与正常应答、失联回调共用一次性取出逻辑。迟到的定时器不得取消已完成请求。
    func expire(after seconds: TimeInterval, error: InferenceError, onTimeout: @escaping @Sendable () -> Void) {
        DispatchQueue.global(qos: .utility).asyncAfter(deadline: .now() + seconds) { [weak self] in
            guard let pending = self?.take() else { return }
            onTimeout()
            pending.resume(throwing: error)
        }
    }

    private func take() -> CheckedContinuation<T, Error>? {
        lock.withLock {
            defer { continuation = nil }
            return continuation
        }
    }
}
