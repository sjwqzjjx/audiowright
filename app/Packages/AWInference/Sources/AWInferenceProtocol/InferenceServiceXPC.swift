// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

/// 经 XPC 传递的服务接口；载荷均为 JSON 编码的 Data（PCM 为小端 Float32 单声道）。
@objc public protocol InferenceServiceXPC {
    func synthesize(_ request: Data, reply: @escaping (_ pcm: Data?, _ metadata: Data?, _ error: Data?) -> Void)
    /// 本机配乐或音效，WAV 保留原始采样率和声道，元数据和错误为 JSON。
    func generate(_ request: Data, reply: @escaping (_ wav: Data?, _ metadata: Data?, _ error: Data?) -> Void)
    func cancel(requestID: String)
    func configure(_ config: Data, reply: @escaping (_ status: Data) -> Void)
    func status(reply: @escaping (_ status: Data) -> Void)
    /// 立刻结束没有在途请求的 TTS 工作进程以释放内存（在忙的不动，之后来请求会重新拉起）。
    /// `unloaded` 是实际结束的进程数。
    func unloadIdleWorkers(reply: @escaping (_ unloaded: Int) -> Void)
    /// App 自己启动录音处理、语音识别进程前占住预算；等空闲的 TTS 进程真正退出后才应答，error 为 JSON。
    func holdMemory(requestID: String, peakMB: Int, reply: @escaping (_ error: Data?) -> Void)
    func releaseMemory(requestID: String)
}

public enum InferenceServiceInfo {
    public static let serviceName = "org.audiowright.InferenceService"
}
