// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

/// 推理服务的 XPC 接口。音频是小端 Float32 PCM（单声道），采样率由 sampleRate 返回。
@objc protocol InferenceServiceProtocol {
    func synthesize(
        text: String,
        voice: String,
        modelDir: String,
        reply: @escaping (_ pcm: Data?, _ sampleRate: Int, _ error: String?) -> Void
    )

    /// 当前服务进程里实际加载模型的次数（验证模型在调用之间常驻）。
    func modelLoadCount(reply: @escaping (_ count: Int) -> Void)

    /// 服务进程自启动以来的物理内存峰值（MB，ledger_phys_footprint_peak，与 `/usr/bin/time -l` 同口径）。
    func peakMemoryMB(reply: @escaping (_ megabytes: Int) -> Void)
}

enum InferenceServiceInfo {
    static let serviceName = "org.audiowright.spike.InferenceService"
}
