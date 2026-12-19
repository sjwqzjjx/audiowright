// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import os
import AWInference
import AWInferenceProtocol

private let log = Logger(subsystem: "org.audiowright.inference", category: "ServiceEndpoint")

/// XPC 的 reply 块可以在任意线程调用一次；包一层以便交给 Task。
private struct Reply<Callback>: @unchecked Sendable {
    let callback: Callback
}

/// 每个连接导出同一个实例。请求和响应都是 JSON；scheduler 为 nil 表示找不到工作进程。
final class ServiceEndpoint: NSObject, InferenceServiceXPC, Sendable {
    static let workerMissingMessage = "推理服务包内缺少 aw-tts-worker"

    private let scheduler: Scheduler?

    init(scheduler: Scheduler?) {
        self.scheduler = scheduler
    }

    func synthesize(_ request: Data, reply: @escaping (_ pcm: Data?, _ metadata: Data?, _ error: Data?) -> Void) {
        let box = Reply(callback: reply)
        let decoded: SynthesisRequest
        do {
            decoded = try JSONDecoder().decode(SynthesisRequest.self, from: request)
        } catch {
            fail(box, InferenceError(.invalidRequest, "请求无法解析：\(error.localizedDescription)"))
            return
        }
        guard let scheduler else {
            fail(box, InferenceError(.modelLoadFailed, Self.workerMissingMessage))
            return
        }
        Task {
            switch await scheduler.submit(decoded) {
            case .success(let output):
                guard let metadata = Self.encode(output.metadata) else {
                    self.fail(box, InferenceError(.synthesisFailed, "结果元数据编码失败"))
                    return
                }
                box.callback(output.pcm, metadata, nil)
            case .failure(let error):
                self.fail(box, error)
            }
        }
    }

    func completeJSON(_ request: Data, reply: @escaping (_ text: Data?, _ metadata: Data?, _ error: Data?) -> Void) {
        let box = Reply(callback: reply)
        let decoded: LlmRequest
        do {
            decoded = try JSONDecoder().decode(LlmRequest.self, from: request)
        } catch {
            fail(box, InferenceError(.invalidRequest, "请求无法解析：\(error.localizedDescription)"))
            return
        }
        guard let scheduler else {
            fail(box, InferenceError(.serviceUnavailable, Self.workerMissingMessage))
            return
        }
        Task {
            switch await scheduler.submitLlm(decoded) {
            case .success(let output):
                guard let metadata = Self.encode(output.metadata) else {
                    self.fail(box, InferenceError(.generationFailed, "结果元数据编码失败"))
                    return
                }
                box.callback(Data(output.text.utf8), metadata, nil)
            case .failure(let error):
                self.fail(box, error)
            }
        }
    }

    func cancel(requestID: String) {
        guard let scheduler else { return }
        Task { await scheduler.cancel(id: requestID) }
    }

    func configure(_ config: Data, reply: @escaping (_ status: Data) -> Void) {
        let box = Reply(callback: reply)
        guard let scheduler else {
            box.callback(Self.unavailableStatus())
            return
        }
        let decoded: ServiceConfig
        do {
            decoded = try JSONDecoder().decode(ServiceConfig.self, from: config)
        } catch {
            log.error("configure 参数无法解析：\(error.localizedDescription, privacy: .public)")
            Task { box.callback(Self.encodeStatus(await scheduler.status())) }
            return
        }
        Task { box.callback(Self.encodeStatus(await scheduler.configure(decoded))) }
    }

    func status(reply: @escaping (_ status: Data) -> Void) {
        let box = Reply(callback: reply)
        guard let scheduler else {
            box.callback(Self.unavailableStatus())
            return
        }
        Task { box.callback(Self.encodeStatus(await scheduler.status())) }
    }

    // MARK: - 编码

    private func fail(_ box: Reply<(Data?, Data?, Data?) -> Void>, _ error: InferenceError) {
        guard let data = Self.encode(error) else {
            // InferenceError 只含字符串，实际不会编码失败；兜底也要保证 reply 被调用一次。
            box.callback(nil, nil, Data(#"{"kind":"synthesisFailed","message":"错误编码失败"}"#.utf8))
            return
        }
        box.callback(nil, nil, data)
    }

    private static func unavailableStatus() -> Data {
        encodeStatus(ServiceStatus(configured: false, degradedReason: workerMissingMessage))
    }

    private static func encodeStatus(_ status: ServiceStatus) -> Data {
        encode(status) ?? Data(#"{"configured":false,"lanes":0,"queued":0,"workers":[]}"#.utf8)
    }

    private static func encode<T: Encodable>(_ value: T) -> Data? {
        do {
            return try JSONEncoder().encode(value)
        } catch {
            log.fault("编码 \(String(describing: T.self), privacy: .public) 失败：\(String(describing: error), privacy: .public)")
            return nil
        }
    }
}
