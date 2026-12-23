// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

/// 对白里“重新合成这一句”：先看费用，再交给正文的渲染器，等新成品就绪。
extension DialogueProject {
    /// 需要用户确认的云端费用说明，本机声音返回 nil。声音由核心给出，与渲染器同一套规则。
    func charge(for id: Int64, price: UInt64) throws -> String? {
        let voice = try project.segmentVoice(segmentId: id, voiceIdDefault: fallback, priceMicroYuanPer10kChars: price)
        guard voice.cloud else { return nil }
        let cost = price == 0 ? "未设置单价" : "约 ¥\(Format.yuanExact(micro: voice.costMicroYuan))"
        return "这一句用的是云端声音，共 \(voice.billedChars) 字，\(cost)，以服务商账单为准。"
    }

    /// `key` 是旧成品的缓存键，换成别的才算完成。
    @MainActor
    func resynthesize(_ id: Int64, replacing key: String, renderer: RenderController,
                      timeout: Duration = .seconds(300)) async throws {
        if let reason = await renderer.regenerate(id) { throw DialogueError(reason) }
        let deadline = ContinuousClock.now + timeout
        while ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(400))
            let project = project
            let (status, path) = try await Task.detached {
                (try project.segment(id: id).status, try project.segmentAudioPath(segmentId: id))
            }.value
            if status == .failed { throw DialogueError("重新合成失败，请在正文中查看原因。") }
            if status == .ready, let path, !path.contains(key) { return }
            if status != .ready, let reason = renderer.playbackBlockedReason(id),
               reason != RenderController.playbackLookupPendingText {
                throw DialogueError("已加入合成队列：\(reason)。完成后点“同步正文改动”。")
            }
        }
        throw DialogueError("合成时间较长，仍在排队。完成后点“同步正文改动”。")
    }
}

extension DialogueProject {
    /// 去标记前给用户看的说明：改几句、要不要再花钱。
    func markerSummary(price: UInt64) throws -> String {
        let edits = Self.markerEdits(try project.segments(chapterId: chapter, offset: 0, limit: .max))
        let spoken = edits.filter { !$0.text.isEmpty }
        let cloud = try spoken.compactMap { edit in
            let voice = try project.segmentVoice(segmentId: edit.id, voiceIdDefault: fallback, priceMicroYuanPer10kChars: price)
            return voice.cloud ? voice.costMicroYuan : nil
        }
        let base = "共 \(edits.count) 句。只改朗读稿，不改原文，可以撤销。"
        guard !spoken.isEmpty else { return base }
        let redo = "其中 \(spoken.count) 句需要重新合成"
        guard !cloud.isEmpty else { return base + redo + "。" }
        let cost = price == 0 ? "未设置单价" : "约 ¥\(Format.yuanExact(micro: cloud.reduce(0, +)))"
        return base + redo + "，\(cloud.count) 句用云端声音，会再次计费，\(cost)，以服务商账单为准。"
    }

    /// 本章朗读稿里的标记一次去掉，整批一步撤销。改过的句子需要重新合成。
    /// `confirmed` 是用户看过的说明；确认期间声音、句子或单价变了就不改，返回新的说明再问一次。
    func removeMarkers(confirmed: String, price: UInt64) throws -> String? {
        // 先记版本再算说明：之后再有改动，写入会因版本不符被拒绝
        let revision = try project.editStatus().revision
        let summary = try markerSummary(price: price)
        guard summary == confirmed else { return summary }
        let rows = try project.segments(chapterId: chapter, offset: 0, limit: .max)
        _ = try project.setSpokenTexts(revision: revision, edits: Self.markerEdits(rows))
        return nil
    }
}
