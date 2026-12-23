// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AppKit
import SwiftUI

/// 书架上对一个项目能做的事：打开、在访达中显示、从书架移除（不删文件）。
extension AppModel {
    func openFromShelf(_ item: RecentProject) {
        if currentRecentID == item.id, project != nil {
            go(.studio)
            return
        }
        leaveMix { [self] in Task { await open(recent: item) } }
    }

    func revealInFinder(_ item: RecentProject) {
        guard let url = recents.resolve(item) else {
            banner = "找不到《\(item.title)》（外置盘未连接？或者项目被移走了）"
            return
        }
        NSWorkspace.shared.activateFileViewerSelecting([url])
    }

    func removeFromShelf(_ item: RecentProject) {
        recents.remove(id: item.id)
    }
}

extension RecentProject {
    var languageLabel: String {
        language.lowercased().hasPrefix("en") ? "English" : "中文"
    }

    var authorLine: String {
        "\(author?.isEmpty == false ? author! : "佚名") · \(languageLabel)"
    }

    var chaptersLabel: String {
        volumeCount > 0 ? "\(volumeCount) 卷 \(chapterCount) 章" : "\(chapterCount) 章"
    }

    var statusLabel: String {
        if progress >= 1 { return "已渲染" }
        if progress <= 0 { return "未开始" }
        return "已渲染 \(Format.percent(progress))"
    }
}

/// 卡片和列表行共用的右键菜单。
struct ShelfMenuItems: View {
    @Environment(AppModel.self) private var model
    let item: RecentProject
    let missing: Bool

    var body: some View {
        Button("打开") { model.openFromShelf(item) }.disabled(missing)
        Button("导出…") { model.exportFromShelf(item) }.disabled(missing)
        Button("在访达中显示") { model.revealInFinder(item) }.disabled(missing)
        Divider()
        Button("从书架移除") { model.removeFromShelf(item) }
    }
}
