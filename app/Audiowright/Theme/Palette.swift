// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 一套配色的一个深 / 浅变体。具体预设见 ThemePresets*.swift。
/// 约定：primary 是主按钮；selText / selFill 是选中态；accent 用于开关、进度和文本标记；
/// amber 专用于“合成中 / 需复听”。
struct Palette: Sendable {
    let isDark: Bool
    let base: Color          // 内容区底色
    let sidebar: Color       // 左侧导航栏底
    let elevated: Color      // 模态面板 / 浮层底
    let panel: Color         // 栏位底（有光晕的配色半透明，透出光晕）
    let card: Color          // 卡片填充
    let field: Color         // 输入框 / 胶囊填充
    let line: Color          // 1px 分隔线 / 卡片描边
    let highlight: Color     // 卡片顶部内高光
    let hover: Color         // 悬停 / 选中底
    let text: Color
    let text2: Color
    let text3: Color
    let accent: Color
    let accentSoft: Color
    let onAccent: Color
    let primary: Color       // 主按钮填充
    let onPrimary: Color     // 主按钮文字
    let selText: Color       // 选中项文字 / 图标
    let selFill: Color       // 选中项底
    let glyph: Color         // 装饰性图标（卡片标题、拖放区）
    let glyphFill: Color     // 装饰性图标的底块
    let amber: Color
    let green: Color
    let red: Color
    let violet: Color
    let glowA: Color         // 左上光晕
    let glowB: Color         // 右下光晕
    let hasGlow: Bool        // 有没有背景光晕（炭灰、墨白没有）
    let roles: [Color]       // 角色色板，12 色

    /// 按角色序号取色，超过 12 个循环使用。
    func role(_ index: Int) -> Color { roles[index % roles.count] }

    /// 用少量关键色构造一套变体，分隔线 / 悬停 / 高光等按深浅自动推导。
    /// - sidebar：导航栏底色，不给就用 panel。
    /// - primary：主按钮（填充色, 文字色），不给就用强调色。
    /// - neutral：选中态和装饰图标用中性色（白 / 黑），强调色只留给开关、进度和标记。
    static func make(
        dark: Bool, base: UInt32, panel: UInt32, card: UInt32, field: UInt32,
        text: (UInt32, UInt32, UInt32), accent: UInt32, onAccent: UInt32,
        glow: (UInt32, Double, UInt32, Double), lineAlpha: Double? = nil,
        status: StatusColors? = nil, roles: [Color]? = nil,
        sidebar: UInt32? = nil, primary: (UInt32, UInt32)? = nil, neutral: Bool = false
    ) -> Palette {
        let ink = Color(hex: text.0)
        let s = status ?? (dark ? .dark : .light)
        let glowless = glow.1 == 0 && glow.3 == 0
        let accentColor = Color(hex: accent)
        let soft = Color(hex: accent, alpha: dark ? 0.14 : 0.12)
        let neutralFill = dark ? Color.white.opacity(0.08) : ink.opacity(0.07)
        return Palette(
            isDark: dark,
            base: Color(hex: base),
            sidebar: Color(hex: sidebar ?? panel, alpha: glowless || sidebar != nil ? 1 : (dark ? 0.55 : 0.6)),
            elevated: Color(hex: sidebar ?? card),
            panel: Color(hex: panel, alpha: glowless ? 1 : (dark ? 0.55 : 0.6)),
            card: Color(hex: card, alpha: glowless ? 1 : (dark ? 0.92 : 0.95)),
            field: Color(hex: field),
            line: dark ? Color.white.opacity(lineAlpha ?? 0.07) : ink.opacity(lineAlpha ?? 0.09),
            highlight: dark ? Color.white.opacity(neutral ? 0 : 0.06) : Color.white.opacity(neutral ? 0 : 0.8),
            hover: dark ? Color.white.opacity(0.05) : ink.opacity(0.045),
            text: ink, text2: Color(hex: text.1), text3: Color(hex: text.2),
            accent: accentColor, accentSoft: soft, onAccent: Color(hex: onAccent),
            primary: primary.map { Color(hex: $0.0) } ?? accentColor,
            onPrimary: primary.map { Color(hex: $0.1) } ?? Color(hex: onAccent),
            selText: neutral ? ink : accentColor,
            selFill: neutral ? neutralFill : soft,
            glyph: neutral ? Color(hex: text.1) : accentColor,
            glyphFill: neutral ? neutralFill : soft,
            amber: s.amber, green: s.green, red: s.red, violet: s.violet,
            glowA: Color(hex: glow.0, alpha: glow.1), glowB: Color(hex: glow.2, alpha: glow.3),
            hasGlow: !glowless,
            roles: roles ?? (dark ? RolePalette.dark : RolePalette.light)
        )
    }
}

/// 状态色：合成中 / 完成 / 失败 / 内存条。
struct StatusColors: Sendable {
    let amber: Color
    let green: Color
    let red: Color
    let violet: Color

    static let dark = StatusColors(amber: Color(hex: 0xFFAE3B), green: Color(hex: 0x62C99B),
                                   red: Color(hex: 0xF0604F), violet: Color(hex: 0xA98BFF))
    static let light = StatusColors(amber: Color(hex: 0xC27A0E), green: Color(hex: 0x2E9E6E),
                                    red: Color(hex: 0xD9473A), violet: Color(hex: 0x7A5BE0))
}

/// 角色色板：12 色，色相间隔均匀；深色版提亮、浅色版压暗，保证在两种底上都分得清。
enum RolePalette {
    static let names = ["紫藤", "青竹", "湖蓝", "橘红", "玫瑰", "金黄",
                        "孔雀", "砖红", "薰衣", "苔绿", "天青", "杏棕"]

    static let dark: [Color] = [0xB49BFF, 0x62C99B, 0x7FA8FF, 0xFF9B6A, 0xFF8FB8, 0xF2CF5B,
                                0x4FD1D9, 0xE8766E, 0xD59BF6, 0xA6CF6B, 0x6CC4FF, 0xD9A877]
        .map { Color(hex: $0) }

    static let light: [Color] = [0x6E4FD8, 0x1F8A5B, 0x2F63D6, 0xC9561E, 0xC23B74, 0x9A7400,
                                 0x0F8C94, 0xB23A33, 0x9440C2, 0x5E8A1C, 0x1C7FC0, 0x8F5E2E]
        .map { Color(hex: $0) }
}

extension Color {
    /// 用 0xRRGGBB 构造颜色。
    init(hex: UInt32, alpha: Double = 1) {
        self.init(
            .sRGB,
            red: Double((hex >> 16) & 0xFF) / 255,
            green: Double((hex >> 8) & 0xFF) / 255,
            blue: Double(hex & 0xFF) / 255,
            opacity: alpha
        )
    }
}

private struct PaletteKey: EnvironmentKey {
    static let defaultValue = ThemePreset.graphite.dark
}

extension EnvironmentValues {
    var palette: Palette {
        get { self[PaletteKey.self] }
        set { self[PaletteKey.self] = newValue }
    }
}

/// 尺寸常量，避免散落的魔法数字。
enum Metrics {
    static let cardRadius: CGFloat = 12
    static let rowRadius: CGFloat = 8
    /// 导航栏收起后的宽度：要能放下系统红绿灯。
    static let railWidth: CGFloat = 76
    static let railExpandedWidth: CGFloat = 208
    static let sidebarWidth: CGFloat = 220
    static let inspectorWidth: CGFloat = 316
    static let headerHeight: CGFloat = 52
}
