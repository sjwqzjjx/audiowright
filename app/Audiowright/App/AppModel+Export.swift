// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

/// 导出面板：打开 / 关闭、跳到未合成的句子、把导出范围排队合成。
extension AppModel {
    /// 打开导出面板（⌘E、侧栏、制作页、页头菜单、检查器、书架右键）。没有打开的书时提示。
    func showExport() {
        guard let store = project else {
            banner = "先打开一本书再导出"
            return
        }
        if exporter?.store !== store {
            exporter = ExportController(store: store, directory: settings.exportDirectory)
        }
        showQueue = false
        sheet = .export
    }

    /// 关闭面板；导出还在进行就取消（已写好的文件保留）。
    func closeExport() {
        if exporter?.isRunning == true { exporter?.cancel() }
        if sheet == .export { sheet = nil }
        if exporter?.isRunning != true { exporter = nil }
    }

    /// 书架右键“导出…”：先打开这本书，再弹面板。
    func exportFromShelf(_ item: RecentProject) {
        Task {
            await open(recent: item)
            if project != nil { showExport() }
        }
    }

    /// 未就绪列表里的“跳到这句”：关面板、切到那一章、读到那一句并选中滚过去。
    func jump(to segment: UnreadySegment) async {
        closeExport()
        go(.studio)
        guard let store = project else { return }
        if store.selectedChapterID != segment.chapterId { await selectChapter(segment.chapterId) }
        guard await store.ensureLoaded(segment.segmentId) else { return }
        store.selectedSegmentID = segment.segmentId
        store.scrollRequest = segment.segmentId
    }

    /// 把导出范围排进渲染队列：要花云端费用时先确认。
    func renderExportRange() async {
        guard exporter != nil else { return }
        await withCostConfirm(.exportRange)
    }

    /// 全选时整本，部分卷时逐卷。
    func enqueueExportRange() async {
        guard let renderer, let exporter else { return }
        if !exporter.hasVolumes || exporter.allVolumesSelected {
            await renderer.enqueueBook()
        } else {
            for id in exporter.store.volumes.map(\.id) where exporter.selectedVolumes.contains(id) {
                await renderer.enqueueVolume(id)
            }
        }
    }
}
