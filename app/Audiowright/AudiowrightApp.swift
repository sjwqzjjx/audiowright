// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// App 空壳：只显示名称和推理服务状态。正式界面另做。

import Foundation
import os
import SwiftUI
import AWInferenceProtocol

@main
struct AudiowrightApp: App {
    var body: some Scene {
        WindowGroup {
            StatusView()
        }
    }
}

private struct StatusView: View {
    @State private var serviceText = "推理服务：查询中…"

    var body: some View {
        VStack(spacing: 12) {
            Text("声剧坊").font(.largeTitle)
            Text(serviceText).foregroundStyle(.secondary)
        }
        .padding(40)
        .task {
            serviceText = await Task.detached { ServiceProbe.describeStatus() }.value
        }
    }
}

/// 同步查询一次服务状态（在后台线程调用）。
private enum ServiceProbe {
    static func describeStatus() -> String {
        let connection = NSXPCConnection(serviceName: InferenceServiceInfo.serviceName)
        connection.remoteObjectInterface = NSXPCInterface(with: InferenceServiceXPC.self)
        connection.resume()
        defer { connection.invalidate() }
        let text = OSAllocatedUnfairLock(initialState: "推理服务：无响应")
        let proxy = connection.synchronousRemoteObjectProxyWithErrorHandler { error in
            text.withLock { $0 = "推理服务连接失败：\(error.localizedDescription)" }
        } as? InferenceServiceXPC
        proxy?.status { data in
            let summary = describe(data)
            text.withLock { $0 = summary }
        }
        return text.withLock { $0 }
    }

    private static func describe(_ data: Data) -> String {
        guard let status = try? JSONDecoder().decode(ServiceStatus.self, from: data) else {
            return "推理服务：状态无法解析"
        }
        guard status.configured else {
            return "推理服务：已连接，未配置" + (status.degradedReason.map { "（\($0)）" } ?? "")
        }
        let model = status.modelID?.rawValue ?? "无模型"
        return "推理服务：\(model)，\(status.lanes) 条通道，排队 \(status.queued)"
    }
}
