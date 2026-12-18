// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 原创的 4 套配色：暖纸阅读、高对比、冷色雾凇、樱粉。
extension ThemePreset {
    /// 暖纸色阅读风：米黄纸张、深褐墨字、朱砂强调；深色是“夜读”棕黑。
    static let sepia = ThemePreset(
        id: "sepia", name: "书页", englishName: "Sepia",
        mood: "米黄纸张、褐墨字、朱砂强调", suited: "长时间校对文本、护眼",
        dark: .make(dark: true, base: 0x1C1814, panel: 0x221D18, card: 0x27211B, field: 0x30291F,
                    text: (0xEADFCB, 0xB3A58E, 0x857965), accent: 0xE08A55, onAccent: 0x25190F,
                    glow: (0x5A3E22, 0.45, 0xA2462B, 0.12)),
        light: .make(dark: false, base: 0xF4ECD8, panel: 0xEFE5CC, card: 0xFAF4E4, field: 0xEADFC6,
                     text: (0x3B2F23, 0x6B5B47, 0x85745C), accent: 0xA2462B, onAccent: 0xFFF4E2,
                     glow: (0xE8C98A, 0.25, 0xC9864E, 0.10))
    )

    /// 高对比：纯黑 / 纯白底，更粗的分隔线，深色用明黄、浅色用深蓝强调。
    static let contrast = ThemePreset(
        id: "contrast", name: "墨白", englishName: "High Contrast",
        mood: "纯黑纯白、粗分隔线、明黄 / 深蓝强调", suited: "弱视、强光环境、投屏演示",
        dark: .make(dark: true, base: 0x000000, panel: 0x000000, card: 0x0D0D0D, field: 0x1A1A1A,
                    text: (0xFFFFFF, 0xDADADA, 0xADADAD), accent: 0xFFD60A, onAccent: 0x000000,
                    glow: (0x000000, 0, 0x000000, 0), lineAlpha: 0.24,
                    status: StatusColors(amber: Color(hex: 0x5AD8FF) /* 合成中用青色，和明黄强调色拉开 */, green: Color(hex: 0x4ADE80),
                                         red: Color(hex: 0xFF6B5E), violet: Color(hex: 0xC4B5FD))),
        light: .make(dark: false, base: 0xFFFFFF, panel: 0xFFFFFF, card: 0xFFFFFF, field: 0xF0F0F0,
                     text: (0x000000, 0x262626, 0x4D4D4D), accent: 0x0040DD, onAccent: 0xFFFFFF,
                     glow: (0xFFFFFF, 0, 0xFFFFFF, 0), lineAlpha: 0.3,
                     status: StatusColors(amber: Color(hex: 0x9A5B00), green: Color(hex: 0x0B7A45),
                                          red: Color(hex: 0xB3261E), violet: Color(hex: 0x5B2DC2)))
    )

    /// 冷色调：石板蓝灰底、冰川青强调。
    static let frost = ThemePreset(
        id: "frost", name: "雾凇", englishName: "Frost",
        mood: "石板蓝灰、冰川青强调、冷雾光晕", suited: "偏好冷静色调、技术向用户",
        dark: .make(dark: true, base: 0x0E141B, panel: 0x121A23, card: 0x17212C, field: 0x1E2A37,
                    text: (0xE6EEF5, 0x9DB0C2, 0x6F8296), accent: 0x5CC8E8, onAccent: 0x06202A,
                    glow: (0x1D4E6E, 0.45, 0x2C3E66, 0.35)),
        light: .make(dark: false, base: 0xEEF3F7, panel: 0xF5F8FB, card: 0xFFFFFF, field: 0xE3EAF1,
                     text: (0x13212E, 0x4A5B6C, 0x6F8092), accent: 0x0E7FA8, onAccent: 0xFFFFFF,
                     glow: (0xB7DCEB, 0.35, 0xC9D6F0, 0.30))
    )

    /// 樱粉：灰紫底、樱花粉强调，柔和不刺眼。
    static let sakura = ThemePreset(
        id: "sakura", name: "樱雾", englishName: "Sakura Mist",
        mood: "灰紫底、樱花粉强调、柔和光晕", suited: "言情 / 童书制作、喜欢柔和色",
        dark: .make(dark: true, base: 0x17121A, panel: 0x1D1720, card: 0x231C27, field: 0x2C2330,
                    text: (0xF3E9F0, 0xB7A5B4, 0x85737F), accent: 0xF27BA7, onAccent: 0x2A0E1B,
                    glow: (0x4A2350, 0.45, 0xF27BA7, 0.10)),
        light: .make(dark: false, base: 0xFBF4F6, panel: 0xFFF8FA, card: 0xFFFFFF, field: 0xF5E8EE,
                     text: (0x2B1A26, 0x66525F, 0x8E7A88), accent: 0xC9467A, onAccent: 0xFFFFFF,
                     glow: (0xF7C6D9, 0.35, 0xE3D3F5, 0.30))
    )
}
