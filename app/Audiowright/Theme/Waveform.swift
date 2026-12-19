// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 装饰用波形振幅：几组正弦叠加，确定性输出（每次绘制一致）。不是真实音频的波形。
enum FakeWave {
    static func amplitude(_ i: Int, seed: Double = 0) -> Double {
        let x = Double(i) + seed * 17
        let a = abs(sin(x * 0.37) * 0.55 + sin(x * 0.11 + 1.3) * 0.35 + sin(x * 1.7) * 0.18)
        let envelope = 0.45 + 0.55 * abs(sin(x * 0.045 + seed))
        return max(0.08, min(1, a * envelope + 0.06))
    }
}

/// 可拖动的波形进度条（播放条用）。拖动时只移动播放头，松手才回调 onSeek（避免拖一下重开很多次流）。
/// `buffered` 之后的部分画得更淡（还没合成）。
struct WaveformScrubber: View {
    @Environment(\.palette) private var p
    let progress: Double
    var buffered: Double = 1
    var enabled = true
    let onSeek: (Double) -> Void
    @State private var dragging: Double?

    var body: some View {
        GeometryReader { geo in
            Canvas { ctx, size in draw(ctx: ctx, size: size) }
                .contentShape(Rectangle())
                .gesture(
                    DragGesture(minimumDistance: 0)
                        .onChanged { dragging = clamp($0.location.x / max(1, geo.size.width)) }
                        .onEnded {
                            let target = clamp($0.location.x / max(1, geo.size.width))
                            dragging = nil
                            onSeek(target)
                        },
                    including: enabled ? .all : .none
                )
        }
    }

    private func clamp(_ v: Double) -> Double { min(max(v, 0), 1) }

    private func draw(ctx: GraphicsContext, size: CGSize) {
        let barWidth: CGFloat = 2
        let step: CGFloat = 4
        let count = Int(size.width / step)
        let playedX = size.width * (dragging ?? progress)
        let bufferedX = size.width * buffered
        for i in 0..<max(0, count) {
            let x = CGFloat(i) * step
            let h = max(2, size.height * 0.9 * FakeWave.amplitude(i))
            let rect = CGRect(x: x, y: (size.height - h) / 2, width: barWidth, height: h)
            let color: Color = x < playedX ? p.accent : p.text3.opacity(x < bufferedX ? 0.55 : 0.22)
            ctx.fill(Path(roundedRect: rect, cornerRadius: barWidth / 2), with: .color(color))
        }
        guard enabled else { return }
        let head = CGRect(x: playedX - 1, y: 0, width: 2, height: size.height)
        ctx.fill(Path(roundedRect: head, cornerRadius: 1), with: .color(p.accent))
    }
}
