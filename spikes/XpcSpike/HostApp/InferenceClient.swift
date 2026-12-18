// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

/// 推理服务返回的一段单声道音频。
struct SynthesizedAudio: Sendable {
    let sampleRate: Int
    let samples: [Float]
}

enum InferenceClientError: Error, Equatable {
    /// 连接断开（服务崩溃、被杀），重试一次后仍失败
    case connectionLost(String)
    /// 服务端推理报错
    case serviceFailed(String)
    /// 服务返回的数据长度不是 Float32 的整数倍
    case malformedAudio(byteCount: Int)
}

/// App 侧的推理服务客户端。
///
/// - 连接懒创建；服务崩溃（中断）或连接失效后，下一次调用会重建连接，launchd 自动重新拉起服务。
/// - 一次调用遇到连接错误时自动重试一次（模型会在新进程里重新加载）。
/// - 服务端推理本身的错误不重试，直接抛出。
final class InferenceClient: @unchecked Sendable {
    private let modelDir: String
    private let lock = NSLock()
    private var connection: NSXPCConnection?
    private var retries = 0

    /// 因连接中断而重试的累计次数（测试和诊断用）。
    var retryCount: Int {
        lock.lock()
        defer { lock.unlock() }
        return retries
    }

    init(modelDir: String) {
        self.modelDir = modelDir
    }

    deinit {
        connection?.invalidate()
    }

    func synthesize(text: String, voice: String) async throws -> SynthesizedAudio {
        try await callWithRetry(text: text, voice: voice, modelDir: modelDir)
    }

    /// 测试用：让服务回传指定秒数的静音，只测 XPC 传输耗时。
    func echoSilence(seconds: Int) async throws -> SynthesizedAudio {
        try await callWithRetry(text: "", voice: "", modelDir: "echo-silence:\(seconds)")
    }

    /// 测试用：服务等待指定毫秒后回传 1 秒静音，用来模拟“请求进行中服务被杀”。
    func slowEcho(milliseconds: Int) async throws -> SynthesizedAudio {
        try await callWithRetry(text: "", voice: "", modelDir: "slow-echo:\(milliseconds)")
    }

    /// 服务进程里实际加载模型的次数。
    func modelLoadCount() async throws -> Int {
        try await query { service, done in service.modelLoadCount(reply: done) }
    }

    /// 服务进程的物理内存峰值（MB）。
    func servicePeakMemoryMB() async throws -> Int {
        try await query { service, done in service.peakMemoryMB(reply: done) }
    }

    /// 发一个只读查询（不重试）：连接断开时抛 connectionLost。
    private func query(
        _ send: @escaping (InferenceServiceProtocol, @escaping (Int) -> Void) -> Void
    ) async throws -> Int {
        let conn = currentConnection()
        return try await withCheckedThrowingContinuation { continuation in
            let once = ResumeOnce(continuation)
            let proxy = conn.remoteObjectProxyWithErrorHandler { error in
                once.resume(throwing: InferenceClientError.connectionLost("\(error)"))
            }
            guard let service = proxy as? InferenceServiceProtocol else {
                once.resume(throwing: InferenceClientError.connectionLost("远端对象类型不对"))
                return
            }
            send(service) { once.resume(returning: $0) }
        }
    }

    private func callWithRetry(text: String, voice: String, modelDir: String) async throws -> SynthesizedAudio {
        do {
            return try await call(text: text, voice: voice, modelDir: modelDir)
        } catch InferenceClientError.connectionLost {
            lock.lock()
            retries += 1
            lock.unlock()
            resetConnection()
            return try await call(text: text, voice: voice, modelDir: modelDir)
        }
    }

    private func call(text: String, voice: String, modelDir: String) async throws -> SynthesizedAudio {
        let conn = currentConnection()
        return try await withCheckedThrowingContinuation { continuation in
            // 连接出错时 errorHandler 和 reply 只会有一个被调用，但仍然加保护，保证只恢复一次
            let once = ResumeOnce(continuation)
            let proxy = conn.remoteObjectProxyWithErrorHandler { error in
                once.resume(throwing: InferenceClientError.connectionLost("\(error)"))
            }
            guard let service = proxy as? InferenceServiceProtocol else {
                once.resume(throwing: InferenceClientError.connectionLost("远端对象类型不对"))
                return
            }
            service.synthesize(text: text, voice: voice, modelDir: modelDir) { pcm, sampleRate, error in
                if let error {
                    once.resume(throwing: InferenceClientError.serviceFailed(error))
                    return
                }
                guard let pcm, pcm.count % MemoryLayout<Float>.size == 0 else {
                    once.resume(throwing: InferenceClientError.malformedAudio(byteCount: pcm?.count ?? 0))
                    return
                }
                let samples = pcm.withUnsafeBytes { Array($0.bindMemory(to: Float.self)) }
                once.resume(returning: SynthesizedAudio(sampleRate: sampleRate, samples: samples))
            }
        }
    }

    private func currentConnection() -> NSXPCConnection {
        lock.lock()
        defer { lock.unlock() }
        if let connection { return connection }
        let conn = NSXPCConnection(serviceName: InferenceServiceInfo.serviceName)
        conn.remoteObjectInterface = NSXPCInterface(with: InferenceServiceProtocol.self)
        // 失效后不能再用，下一次调用新建；中断（服务崩溃）后连接本身仍可用，launchd 会重新拉起服务
        conn.invalidationHandler = { [weak self] in self?.dropConnection(conn) }
        conn.resume()
        connection = conn
        return conn
    }

    private func dropConnection(_ conn: NSXPCConnection) {
        lock.lock()
        defer { lock.unlock() }
        if connection === conn { connection = nil }
    }

    private func resetConnection() {
        lock.lock()
        let old = connection
        connection = nil
        lock.unlock()
        old?.invalidate()
    }
}

/// 把 continuation 包一层，保证只恢复一次（XPC 的回调可能来自不同线程）。
private final class ResumeOnce<T>: @unchecked Sendable {
    private let lock = NSLock()
    private var continuation: CheckedContinuation<T, Error>?

    init(_ continuation: CheckedContinuation<T, Error>) {
        self.continuation = continuation
    }

    func resume(returning value: T) {
        take()?.resume(returning: value)
    }

    func resume(throwing error: Error) {
        take()?.resume(throwing: error)
    }

    private func take() -> CheckedContinuation<T, Error>? {
        lock.lock()
        defer { lock.unlock() }
        let c = continuation
        continuation = nil
        return c
    }
}
