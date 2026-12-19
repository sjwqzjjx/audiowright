// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 自动生成的封面：按书名哈希挑渐变与意象符号；中文书名竖排，英文横排衬线。
struct BookCover: View {
    let title: String
    var dimmed = false

    private struct Style {
        let top: Color, bottom: Color, ink: Color, symbol: String
    }

    private static let styles: [Style] = [
        Style(top: Color(hex: 0x3B4A5A), bottom: Color(hex: 0x1E2630), ink: Color(hex: 0xE8E2D4), symbol: "mountain.2"),
        Style(top: Color(hex: 0x5A3B3B), bottom: Color(hex: 0x2A1C1C), ink: Color(hex: 0xF0DCCB), symbol: "moon.stars"),
        Style(top: Color(hex: 0x2F4A3E), bottom: Color(hex: 0x16241E), ink: Color(hex: 0xDDEBD8), symbol: "leaf"),
        Style(top: Color(hex: 0x4A4130), bottom: Color(hex: 0x231F17), ink: Color(hex: 0xF2E6C4), symbol: "sun.haze"),
        Style(top: Color(hex: 0x3A3550), bottom: Color(hex: 0x1B1828), ink: Color(hex: 0xE2DDF5), symbol: "bird"),
        Style(top: Color(hex: 0x2E4552), bottom: Color(hex: 0x14212A), ink: Color(hex: 0xD6EAF2), symbol: "water.waves"),
    ]

    /// 稳定哈希（String.hashValue 每次启动会变）。
    private var style: Style {
        let sum = title.unicodeScalars.reduce(UInt32(7)) { ($0 &* 31) &+ $1.value }
        return Self.styles[Int(sum % UInt32(Self.styles.count))]
    }

    private var vertical: Bool {
        title.unicodeScalars.contains { $0.value >= 0x4E00 && $0.value <= 0x9FFF } && title.count <= 8
    }

    var body: some View {
        let s = style
        GeometryReader { geo in
            let side = min(geo.size.width, geo.size.height)
            ZStack {
                LinearGradient(colors: [s.top, s.bottom], startPoint: .top, endPoint: .bottom)
                Image(systemName: s.symbol)
                    .font(.system(size: side * 0.5))
                    .foregroundStyle(s.ink.opacity(0.13))
                    .offset(x: geo.size.width * 0.22, y: geo.size.height * 0.18)
                titleText(size: side)
                    .foregroundStyle(s.ink)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: vertical ? .topLeading : .bottomLeading)
                    .padding(side * 0.1)
            }
        }
        .saturation(dimmed ? 0 : 1)
        .opacity(dimmed ? 0.5 : 1)
        .clipShape(RoundedRectangle(cornerRadius: 9, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 9, style: .continuous).strokeBorder(Color.white.opacity(0.08)))
    }

    @ViewBuilder private func titleText(size s: CGFloat) -> some View {
        if vertical {
            VStack(spacing: 0) {
                ForEach(Array(title.enumerated()), id: \.offset) { _, ch in
                    Text(String(ch)).font(.system(size: s * 0.17, weight: .bold, design: .serif))
                }
            }
        } else {
            Text(title).font(.system(size: s * 0.15, weight: .semibold, design: .serif))
                .lineLimit(3).minimumScaleFactor(0.5)
        }
    }
}
