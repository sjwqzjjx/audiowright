// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 换书前等用户决定的事：处理完未应用的混音修改，再接着做 `next`。
struct MixExit {
    let session: MixSession
    let next: @MainActor () -> Void
}

/// 离开当前页面或换书前的检查。声音库和混音都是普通页面，侧栏随时能点，不能悄悄丢东西。
extension AppModel {
    /// 正在录音时不离开声音库：留在后台录会忘记关麦克风，直接停又会丢掉录音。
    func blockedByRecording() -> Bool {
        guard nav == .voices, voiceStudio.recorder.purpose != nil else { return false }
        banner = "正在录音，请先结束或放弃录音，再离开声音库"
        return true
    }

    /// 要换书时调用。没有未应用的混音修改就直接执行。
    func leaveMix(then next: @escaping @MainActor () -> Void) {
        guard let session = mixSession else { return next() }
        guard !session.busy else {
            banner = "混音正在写入或导出，请等它完成，或先取消导出"
            return
        }
        guard !session.drafts.isEmpty else { return next() }
        mixExit = MixExit(session: session, next: next)
    }

    /// 应用失败时回到混音页面，错误显示在那里，剩下的修改保留。
    func finishMixExit(_ exit: MixExit, applying: Bool) async {
        mixExit = nil
        if applying {
            await exit.session.applyDrafts()
            guard exit.session.error == nil, exit.session.drafts.isEmpty else { return go(.studio) }
        } else {
            exit.session.discardDrafts()
        }
        exit.next()
    }
}

extension View {
    @MainActor func mixExitDialog(_ model: AppModel) -> some View {
        let shown = Binding(get: { model.mixExit != nil }, set: { if !$0 { model.mixExit = nil } })
        return confirmationDialog("有 \(model.mixExit?.session.drafts.count ?? 0) 条音轨的修改还没应用",
                                  isPresented: shown, presenting: model.mixExit) { exit in
            Button("应用并继续") { Task { await model.finishMixExit(exit, applying: true) } }
            Button("放弃修改", role: .destructive) { Task { await model.finishMixExit(exit, applying: false) } }
            Button("取消", role: .cancel) {}
        } message: { _ in
            Text("接下来会换到另一本书，未应用的混音修改不会保留。")
        }
    }
}
