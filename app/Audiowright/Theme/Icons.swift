// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AppKit
import SwiftUI

/// 从包资源 Icons/ 读取用户图标包的模板 PNG，并缓存。
@MainActor
enum IconStore {
    private static var cache: [String: NSImage] = [:]

    static func image(_ name: String, template: Bool = true) -> NSImage? {
        let key = "\(name)|\(template)"
        if let hit = cache[key] { return hit }
        guard
            let url = Bundle.main.url(forResource: name, withExtension: "png"),
            let img = NSImage(contentsOf: url)
        else { return nil }
        img.isTemplate = template
        cache[key] = img
        return img
    }
}

/// 图标包里的模板图标，按前景色着色。找不到时退回 SF Symbol，方便发现缺图。
struct AWIcon: View {
    let name: String
    var size: CGFloat = 16

    init(_ name: String, size: CGFloat = 16) {
        self.name = name
        self.size = size
    }

    var body: some View {
        Group {
            if let img = IconStore.image(name) {
                Image(nsImage: img)
                    .renderingMode(.template)
                    .resizable()
                    .interpolation(.high)
            } else {
                Image(systemName: "questionmark.square.dashed").resizable()
            }
        }
        .aspectRatio(contentMode: .fit)
        .frame(width: size, height: size)
    }
}

/// 合成中图标：持续旋转。用 TimelineView 驱动，懒加载列表里也稳定。
struct SpinningIcon: View {
    var name = "status-rendering"
    var size: CGFloat = 16

    var body: some View {
        TimelineView(.animation) { ctx in
            let t = ctx.date.timeIntervalSinceReferenceDate
            AWIcon(name, size: size)
                .rotationEffect(.degrees((t * 220).truncatingRemainder(dividingBy: 360)))
        }
    }
}

/// App 图标（彩色，非模板）。
struct AppLogo: View {
    var size: CGFloat = 24

    var body: some View {
        Group {
            if let img = IconStore.image("app-logo", template: false) {
                Image(nsImage: img).resizable().interpolation(.high)
            } else {
                RoundedRectangle(cornerRadius: 6).fill(Color(hex: 0x1E1A33))
            }
        }
        .frame(width: size, height: size)
        .clipShape(RoundedRectangle(cornerRadius: size * 0.24, style: .continuous))
    }
}
