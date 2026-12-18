// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 一套配色：名字 + 深色 / 浅色两个变体。侧栏太阳 / 月亮按钮在同一套里切换深浅。
struct ThemePreset: Identifiable, Sendable {
    let id: String
    let name: String
    let englishName: String
    let mood: String        // 一句话风格
    let suited: String      // 适合场景
    let dark: Palette
    let light: Palette

    func palette(dark isDark: Bool) -> Palette { isDark ? dark : light }

    static let all: [ThemePreset] = [graphite, plum, abyss, sepia, contrast, frost, sakura]

    static func find(_ id: String?) -> ThemePreset? {
        guard let id else { return nil }
        return all.first { $0.id == (retired[id] ?? id) }
    }

    /// 已下线的配色 id → 替代配色（旧偏好里存的 id 自动回落）。
    static let retired = ["celadon": "graphite"]
}

extension ThemePreset {
    /// 默认：中性炭灰。主按钮白底黑字，选中态用浅底 + 白字，青绿只留给开关和文本标记；没有光晕。
    /// 浅色版反转：白底、浅灰侧栏、黑色主按钮。
    static let graphite = ThemePreset(
        id: "graphite", name: "炭灰", englishName: "Graphite",
        mood: "中性近黑、白色主按钮、青绿标记、无光晕", suited: "默认；长时间制作、偏好素净",
        dark: .make(dark: true, base: 0x111111, panel: 0x141414, card: 0x1A1A1A, field: 0x1F1F1F,
                    text: (0xEDEDED, 0x9A9A9A, 0x686868), accent: 0x2BB5A0, onAccent: 0x06231E,
                    glow: (0x000000, 0, 0x000000, 0), lineAlpha: 0.075,
                    sidebar: 0x171717, primary: (0xF2F2F2, 0x111111), neutral: true),
        light: .make(dark: false, base: 0xFFFFFF, panel: 0xFAFAFA, card: 0xFAFAFA, field: 0xF2F2F2,
                     text: (0x171717, 0x5E5E5E, 0x8C8C8C), accent: 0x0E8F7C, onAccent: 0xFFFFFF,
                     glow: (0xFFFFFF, 0, 0xFFFFFF, 0), lineAlpha: 0.09,
                     sidebar: 0xF5F5F5, primary: (0x171717, 0xFFFFFF), neutral: true)
    )

    /// 图标包原生配色：近黑 zinc 融一点 Night Plum / Paper 暖白，强调色 Coral（来自图标包）。
    static let plum = ThemePreset(
        id: "plum", name: "夜梅", englishName: "Night Plum",
        mood: "图标包原生配色：夜梅紫底、珊瑚橙强调", suited: "长时间制作、喜欢暖色强调",
        dark: .make(dark: true, base: 0x111016, panel: 0x15141B, card: 0x1A1921, field: 0x222029,
                    text: (0xECEAF2, 0xA09DAD, 0x6C6979), accent: 0xF2734B, onAccent: 0x1E1A33,
                    glow: (0x3B2E6E, 0.55, 0xF2734B, 0.10)),
        light: .make(dark: false, base: 0xFBF3E3, panel: 0xFFF8EC, card: 0xFFFCF6, field: 0xF4EBDA,
                     text: (0x1E1A33, 0x5D5870, 0x857F92), accent: 0xE9643B, onAccent: 0xFFF6E5,
                     glow: (0xFFAE3B, 0.18, 0xF2734B, 0.10))
    )

    /// 参考一类“近黑 zinc + 电光蓝”的专业音频工具风格。
    static let abyss = ThemePreset(
        id: "abyss", name: "深空", englishName: "Abyss",
        mood: "纯黑 zinc 底、电光蓝强调、藏青与酒红暗光", suited: "暗环境、夜间剪辑",
        dark: .make(dark: true, base: 0x09090B, panel: 0x0F0F12, card: 0x141418, field: 0x1C1C21,
                    text: (0xF4F4F5, 0xA1A1AA, 0x71717A), accent: 0x3B82F6, onAccent: 0xFFFFFF,
                    glow: (0x1E2A5A, 0.55, 0x5B2340, 0.30)),
        light: .make(dark: false, base: 0xF7F7F8, panel: 0xFFFFFF, card: 0xFFFFFF, field: 0xEFEFF2,
                     text: (0x18181B, 0x52525B, 0x74747F), accent: 0x2563EB, onAccent: 0xFFFFFF,
                     glow: (0x93C5FD, 0.25, 0xF9A8D4, 0.14))
    )
}
