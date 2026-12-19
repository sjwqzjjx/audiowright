// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

/// 播放器的导航：播放 / 暂停切换、上一句 / 下一句、找下一个朗读章。
extension ChapterPlayer {
    /// 播放中（含缓冲）→ 暂停；暂停或停止 → 继续。
    func toggle() {
        switch state {
        case .playing, .buffering: pause()
        case .paused, .stopped: resume()
        }
    }

    /// 上 / 下一句（按时间线），保持播放或暂停。第一句再“上一句”回到章首；最后一句再“下一句”不动。
    /// 还在章首停顿里（没有当前句）时“下一句”到第一句。
    func step(_ offset: Int) async {
        guard let chapter = chapterID, let line = timeline, let first = line.entries.first else { return }
        let target: Int64?
        if let current = currentSegmentID {
            target = line.neighbor(of: current, offset: offset)
        } else {
            target = offset > 0 ? first.segmentId : nil
        }
        if let target, let ms = line.start(of: target) {
            await open(chapter: chapter, start: .ms(ms))
        } else if offset < 0 {
            await open(chapter: chapter, start: .ms(0))
        }
    }

    /// 章序里 after 之后第一个朗读的章（不朗读的章跳过）；没有了返回 nil。
    nonisolated static func nextNarrated(after id: Int64, in chapters: [ChapterInfo]) -> Int64? {
        guard let i = chapters.firstIndex(where: { $0.id == id }) else { return nil }
        return chapters[(i + 1)...].first { $0.narrate }?.id
    }
}
