// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

/// 经 XPC 传递的服务接口；载荷均为 JSON 编码的 Data（PCM 为小端 Float32 单声道）。
@objc public protocol InferenceServiceXPC {
    func synthesize(_ request: Data, reply: @escaping (_ pcm: Data?, _ metadata: Data?, _ error: Data?) -> Void)
    func cancel(requestID: String)
    func configure(_ config: Data, reply: @escaping (_ status: Data) -> Void)
    func status(reply: @escaping (_ status: Data) -> Void)
    /// 立刻结束没有在途请求的 TTS 工作进程以释放内存（在忙的不动，之后来请求会重新拉起）。
    /// `unloaded` 是实际结束的进程数。
    func unloadIdleWorkers(reply: @escaping (_ unloaded: Int) -> Void)
}

public enum InferenceServiceInfo {
    public static let serviceName = "org.audiowright.InferenceService"
}
