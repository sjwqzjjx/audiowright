// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

/// 导出面板的冒烟页：表单、导出中、完成、未就绪报错、超过 255 章。
extension SmokeFixture {
    static func openExport(_ page: SmokePage, _ model: AppModel) async {
        model.settings.exportDirectory = directory.appendingPathComponent("exports", isDirectory: true)
        switch page {
        case .exportDone:
            // 6 章小书，等假引擎全部合成完再导出
            guard let (url, _) = await create("夜行者", text: SmokeBooks.flat) else { return }
            await model.open(url: url)
            guard let store = model.project else { return }
            await model.renderer?.enqueueBook()
            for _ in 0..<600 {
                await store.refreshAllStatuses()
                if let s = store.bookStatus, s.total > 0, s.ready == s.total { break }
                try? await Task.sleep(for: .milliseconds(200))
            }
            model.showExport()
            model.exporter?.srt = true
            model.exporter?.start()
        case .exportLimit:
            let text = (1...300).map { "第\($0)章 第\($0)回\n这一回只有一句。" }.joined(separator: "\n") + "\n"
            guard let (url, _) = await create("长篇连载", text: text) else { return }
            await model.open(url: url)
            model.showExport()
        default:
            guard let (url, _) = await create("青崖录", text: SmokeBooks.volumes) else { return }
            await model.open(url: url)
            model.renderer?.pause()
            model.showExport()
            if page == .exportFailed { model.exporter?.start() }
            if page == .exportProgress {
                model.exporter?.preview(.running(ExportController.Progress(
                    fileIndex: 1, fileCount: 3, chapterDone: 6, chapterTotal: 12, phase: .encoding,
                    finished: ["青崖录 - 少年.m4b"], bitrate: 64)))
            }
        }
    }
}
