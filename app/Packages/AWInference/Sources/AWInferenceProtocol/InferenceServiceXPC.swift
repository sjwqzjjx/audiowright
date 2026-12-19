// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

/// 经 XPC 传递的服务接口；载荷均为 JSON 编码的 Data（PCM 为小端 Float32 单声道）。
@objc public protocol InferenceServiceXPC {
    func synthesize(_ request: Data, reply: @escaping (_ pcm: Data?, _ metadata: Data?, _ error: Data?) -> Void)
    /// 本机 LLM 的一次 JSON 约束生成；request 是 JSON 编码的 LlmRequest，text 是 UTF-8 的生成结果，metadata 是 LlmMetadata。
    func completeJSON(_ request: Data, reply: @escaping (_ text: Data?, _ metadata: Data?, _ error: Data?) -> Void)
    /// 取消合成或 LLM 请求。
    func cancel(requestID: String)
    func configure(_ config: Data, reply: @escaping (_ status: Data) -> Void)
    func status(reply: @escaping (_ status: Data) -> Void)
}

public enum InferenceServiceInfo {
    public static let serviceName = "org.audiowright.InferenceService"
}
