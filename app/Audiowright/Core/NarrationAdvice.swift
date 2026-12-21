// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

/// 导入向导最后一步的推荐：单人朗读还是多人演播（设计 §10.3），附一行中文理由。
///
/// 按朗读章里引号台词的文字占比判断：至少 `minLines` 处引号对话，且台词文字占正文
/// `thresholdPercent`% 以上时推荐多人演播，否则单人朗读。
struct NarrationAdvice: Equatable {
    /// 台词文字占正文的比例下限（百分比）。
    static let thresholdPercent: UInt64 = 15
    /// 引号对话处数下限：太少时分角色没有意义。
    static let minLines: UInt32 = 10

    let mode: NarrationMode
    let reason: String

    init(_ stats: DialogueStats) {
        guard stats.totalChars > 0 else {
            mode = .single
            reason = "没有读到正文文字，默认单人朗读"
            return
        }
        let percent = (stats.dialogueChars.saturating_mul(100) + stats.totalChars / 2) / stats.totalChars
        if stats.dialogueSegments < Self.minLines {
            mode = .single
            reason = "引号对话只有 \(stats.dialogueSegments) 处，推荐单人朗读"
        } else if stats.dialogueChars.saturating_mul(100) >= stats.totalChars.saturating_mul(Self.thresholdPercent) {
            mode = .multi
            reason = "台词约占正文 \(percent)%（\(stats.dialogueSegments) 处引号对话），推荐多人演播"
        } else {
            mode = .single
            reason = "台词约占正文 \(percent)%，以叙述为主，推荐单人朗读"
        }
    }
}

private extension UInt64 {
    func saturating_mul(_ other: UInt64) -> UInt64 {
        let (value, overflow) = multipliedReportingOverflow(by: other)
        return overflow ? .max : value
    }
}
