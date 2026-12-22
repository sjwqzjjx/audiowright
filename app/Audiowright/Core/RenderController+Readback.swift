// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

/// 低内存档逐句回听：回听的识别进程不经推理服务的内存预算，开始前暂停渲染并等在飞的句子合成完，
/// 结束后只恢复回听自己暂停的（用户手动暂停、选角、云端提示的暂停都保持）。
/// 等完之后请推理服务卸载空闲的 TTS 工作进程（见 readbackHold）。
extension RenderController {
    /// 暂停并保持，再等在飞的句子合成完（最多 drainTimeout）。返回是否等到清空。
    @discardableResult
    func beginReadbackHold(drainTimeout: Duration = .seconds(60)) async -> Bool {
        if !isHeldForReadback {
            isHeldForReadback = true
            if state != .paused, !state.isUnavailable {
                pauseRenderer()
                pausedForReadback = true
            }
        }
        return await drainInFlight(timeout: drainTimeout, timeoutNote: "readback_drain_timeout") {
            self.isHeldForReadback
        }
    }

    /// 回听结束（完成、取消、关闭）：是回听暂停的才自动继续。
    func endReadbackHold() {
        guard isHeldForReadback else { return }
        isHeldForReadback = false
        let shouldResume = pausedForReadback && !manuallyPaused && resumeBlockedReason == nil
        pausedForReadback = false
        if shouldResume { resumeInternally() }
    }

    /// 给回听面板用的回调；低内存档以外返回 nil（不暂停）。
    /// 开始时先暂停渲染、等在飞的合成完，再请推理服务卸载空闲的 TTS 工作进程（unloadIdle），
    /// 让识别模型不和 TTS 模型同时驻留。卸载失败不挡回听（之后仍按 idleTimeout 回收）。
    func readbackHold(lowMemory: Bool = ReadbackMemoryPolicy.pausesRendering(),
                      unloadIdle: (@MainActor () async -> Void)? = nil) -> ReadbackRenderHold? {
        guard lowMemory else { return nil }
        return ReadbackRenderHold(begin: { [weak self] in
            guard let self else { return }
            await self.beginReadbackHold()
            guard self.isHeldForReadback else { return }
            await unloadIdle?()
        }, end: { [weak self] in self?.endReadbackHold() })
    }
}
