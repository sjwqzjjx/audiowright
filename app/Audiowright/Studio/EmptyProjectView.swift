// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 制作页的空状态：没有打开的项目，或项目里没有章节。
struct EmptyProjectView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    var message = "还没有打开的项目。"

    var body: some View {
        VStack(spacing: 14) {
            AWIcon("book-cover", size: 30).foregroundStyle(p.glyph)
                .frame(width: 60, height: 60)
                .background(RoundedRectangle(cornerRadius: 16).fill(p.glyphFill))
            Text(message).font(.system(size: 16, weight: .semibold))
            Text("从书架打开一本书，或者导入 EPUB / MOBI / PDF / TXT / Markdown 开始做有声书。")
                .font(.system(size: 12.5)).foregroundStyle(p.text2)
            HStack(spacing: 10) {
                Button("回到书架") { model.go(.shelf) }.buttonStyle(GhostButtonStyle(height: 32))
                Button("导入书籍…") { model.beginImport() }.buttonStyle(PrimaryButtonStyle(height: 32))
            }
            .padding(.top, 4)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .modifier(WindowDragArea())
    }
}
