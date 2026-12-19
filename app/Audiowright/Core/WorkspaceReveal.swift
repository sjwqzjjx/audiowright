// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AppKit

/// 在访达里显示文件（测试宿主里不弹访达）。
@MainActor
enum WorkspaceReveal {
    static func reveal(_ url: URL) {
        guard !LaunchOptions.isTestHost else { return }
        NSWorkspace.shared.activateFileViewerSelecting([url])
    }
}
