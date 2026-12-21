// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

/// 界面上的数字格式：字数、时长、相对时间。
enum Format {
    /// 12,345 字 / 4.1 万字
    static func wan(_ chars: UInt64) -> String {
        chars >= 10_000 ? String(format: "%.1f 万字", Double(chars) / 10_000) : "\(Int(chars).formatted()) 字"
    }

    /// 约 3 小时 / 约 12 分钟 / 不到 1 分钟
    static func duration(ms: UInt64) -> String {
        let minutes = Double(ms) / 60_000
        if minutes >= 60 { return String(format: "约 %.0f 小时", minutes / 60) }
        if minutes >= 1 { return String(format: "约 %.0f 分钟", minutes) }
        return "不到 1 分钟"
    }

    /// 时:分:秒 或 分:秒
    static func clock(seconds: Double) -> String {
        let s = max(0, Int(seconds))
        return s >= 3600 ? String(format: "%d:%02d:%02d", s / 3600, s / 60 % 60, s % 60)
            : String(format: "%02d:%02d", s / 60, s % 60)
    }

    /// 刚刚 / 10 分钟前 / 3 小时前 / 2 天前 / 日期
    static func relative(_ date: Date, now: Date = .now) -> String {
        let s = now.timeIntervalSince(date)
        if s < 60 { return "刚刚" }
        if s < 3600 { return "\(Int(s / 60)) 分钟前" }
        if s < 86_400 { return "\(Int(s / 3600)) 小时前" }
        if s < 86_400 * 7 { return "\(Int(s / 86_400)) 天前" }
        return date.formatted(date: .abbreviated, time: .omitted)
    }

    /// 0.42 → 42%
    static func percent(_ fraction: Double) -> String { "\(Int((max(0, min(1, fraction)) * 100).rounded(.down)))%" }

    /// 微元 → 输入框里的元（最多两位小数，去掉末尾的 0）：5_000_000 → "5"，1_250_000 → "1.25"
    /// 元，保留到微元（设置页回填用：四舍五入到分再保存会悄悄改掉金额）。
    static func yuanExact(micro: UInt64) -> String {
        let whole = micro / 1_000_000, frac = micro % 1_000_000
        guard frac > 0 else { return "\(whole)" }
        var digits = String(format: "%06llu", frac)
        while digits.hasSuffix("0") { digits.removeLast() }
        return "\(whole).\(digits)"
    }

    static func yuan(micro: UInt64) -> String {
        let cents = (micro + 5_000) / 10_000
        let whole = cents / 100, frac = cents % 100
        if frac == 0 { return "\(whole)" }
        return frac % 10 == 0 ? "\(whole).\(frac / 10)" : String(format: "%llu.%02llu", whole, frac)
    }

    /// 输入框里的元 → 微元；不是非负数字时返回 nil。
    static func micro(yuan text: String) -> UInt64? {
        let t = text.trimmingCharacters(in: .whitespaces)
        guard let v = Decimal(string: t, locale: Locale(identifier: "en_US_POSIX")), v >= 0,
              t.allSatisfy({ $0.isNumber || $0 == "." }) else { return nil }
        return NSDecimalNumber(decimal: v * 1_000_000).uint64Value
    }
}
