// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 建项目进度：第 N / M 章，可取消。
struct ImportProgressStep: View {
    @Environment(\.palette) private var p
    let store: ImportStore

    private var fraction: Double {
        store.progress.total == 0 ? 0 : Double(store.progress.done) / Double(store.progress.total)
    }

    var body: some View {
        VStack(spacing: 16) {
            Spacer()
            AWIcon("chapters", size: 30).foregroundStyle(p.glyph)
                .frame(width: 60, height: 60)
                .background(RoundedRectangle(cornerRadius: 16).fill(p.glyphFill))
            Text("正在建《\(store.preview?.title ?? "")》").font(.system(size: 16, weight: .semibold))
            ProgressBar(value: fraction, height: 6).frame(width: 360)
            Text("第 \(store.progress.done) / \(store.progress.total) 章 · 断句、写入项目")
                .font(.system(size: 12.5).monospacedDigit()).foregroundStyle(p.text2)
            Text(store.destinationDirectory.path).font(.system(size: 11)).foregroundStyle(p.text3)
                .lineLimit(1).truncationMode(.middle).frame(maxWidth: 420)
            Spacer()
        }
        .frame(maxWidth: .infinity)
    }
}
