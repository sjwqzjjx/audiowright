// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// exportBook 的可取消版本：UniFFI 不会把 Swift 的 Task 取消传到 Rust，这里在
// withTaskCancellationHandler 里触发 CancelToken，Rust 端在块之间停下并删掉正在写的文件。

import Foundation

/// 与 `exportBook` 相同，但调用它的 Task 被取消时会触发 `cancel`，导出随之停下并抛
/// `ExportError.Cancelled`。已写好的文件保留，并已通过 `ExportListener.onFileFinished` 告知。
/// App 请用这个函数，不要直接调 `exportBook`（直接调时 Task 取消停不了导出）。
public func exportBookCancellable(
    project: Project,
    options: ExportOptions,
    encoder: AacFrameEncoder,
    listener: ExportListener,
    cancel: CancelToken = CancelToken()
) async throws -> [ExportedFile] {
    try await withTaskCancellationHandler {
        try await exportBook(project: project, options: options, encoder: encoder,
                             listener: listener, cancel: cancel)
    } onCancel: {
        cancel.cancel()
    }
}
