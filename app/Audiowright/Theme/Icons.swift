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

/// 合成中图标：持续旋转。动画交给 Core Animation，不逐帧重算界面，不占主线程。
struct SpinningIcon: View {
    var name = "status-rendering"
    var size: CGFloat = 16
    let tint: Color

    var body: some View {
        SpinningLayer(image: IconStore.image(name), tint: NSColor(tint))
            .frame(width: size, height: size)
            .accessibilityHidden(true)
    }
}

private struct SpinningLayer: NSViewRepresentable {
    let image: NSImage?
    let tint: NSColor

    func makeNSView(context: Context) -> SpinningLayerView { SpinningLayerView() }
    func updateNSView(_ view: SpinningLayerView, context: Context) { view.show(image, tint: tint) }
}

/// 一个用图标当蒙版、按颜色填充的图层，绕中心匀速旋转。
private final class SpinningLayerView: NSView {
    private static let secondsPerTurn = 360.0 / 220
    private static let animationKey = "spin"
    private let icon = CALayer()
    private let shape = CALayer()

    override init(frame: NSRect) {
        super.init(frame: frame)
        wantsLayer = true
        shape.contentsGravity = .resizeAspect
        icon.mask = shape
        layer?.addSublayer(icon)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) { fatalError("不支持从 nib 创建") }

    // 只是装饰，点击交给下面的按钮
    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    func show(_ image: NSImage?, tint: NSColor) {
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        shape.contents = image
        icon.backgroundColor = tint.cgColor
        CATransaction.commit()
    }

    override func layout() {
        super.layout()
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        icon.bounds = CGRect(origin: .zero, size: bounds.size)
        icon.position = CGPoint(x: bounds.midX, y: bounds.midY)
        shape.frame = icon.bounds
        CATransaction.commit()
    }

    /// 离开窗口时系统会去掉动画，回到窗口要重新加上。
    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        icon.removeAnimation(forKey: Self.animationKey)
        guard window != nil else { return }
        let spin = CABasicAnimation(keyPath: "transform.rotation.z")
        spin.fromValue = 0
        spin.toValue = -2 * Double.pi
        spin.duration = Self.secondsPerTurn
        spin.repeatCount = .infinity
        spin.isRemovedOnCompletion = false
        icon.add(spin, forKey: Self.animationKey)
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
