// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

extension AppModel {
    /// 角色改名没成的原因；taken 是新名字已经属于的另一个角色，可以问用户要不要合并。
    enum RenameProblem: Equatable {
        case refused(String)
        case taken(id: Int64, name: String)
    }

    /// 全书给角色改名：台词按编号归属角色，所有章节一起变，已合成的句子不受影响。成功返回 nil。
    func renameCharacter(_ id: Int64, to name: String) async -> RenameProblem? {
        guard let store = project else { return .refused("项目已关闭。") }
        let core = store.project
        do {
            let outcome = try await Task.detached { try core.renameCharacter(characterId: id, name: name) }.value
            switch outcome {
            case .renamed:
                await store.reloadVoiceAndCharacters()
                return nil
            case let .taken(characterId, name): return .taken(id: characterId, name: name)
            }
        } catch {
            return .refused(CoreErrorText.message(error))
        }
    }

    /// 不能改名的原因；nil = 可以改。选角草稿按名字指向角色，没结束前改名会对不上。
    var renameBlockedReason: String? {
        switch casting?.phase {
        case nil, .idle: nil
        case .review: "有一次选角还在等审核：先在上面的“待审核”里应用或放弃，再改名"
        case .running, .paused: "选角还没结束：先等它完成并应用，或放弃，再改名"
        }
    }
}

/// 角色库里“改名”的小表单。新名字已经有人用时，改为询问要不要合并成同一个角色。
struct RenameCharacterForm: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let character: CharacterInfo
    let onClose: () -> Void
    @State private var name = ""
    @State private var problem: AppModel.RenameProblem?
    @State private var saving = false
    @FocusState private var focused: Bool

    private var unchanged: Bool {
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty || trimmed == character.name
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            TextField("新的角色名", text: $name)
                .textFieldStyle(.plain).fieldBox(focused: focused).focused($focused)
                .onSubmit(rename).onExitCommand(perform: onClose)
                .onChange(of: name) { problem = nil }
            message.font(.system(size: 11)).fixedSize(horizontal: false, vertical: true)
            HStack {
                if case let .taken(id, target) = problem {
                    Button("合并到“\(target)”") { merge(into: id) }
                } else {
                    Button("全书改名", action: rename).disabled(saving || unchanged)
                }
                Button("取消", action: onClose)
            }
        }
        .onAppear { name = character.name; focused = true }
    }

    @ViewBuilder private var message: some View {
        switch problem {
        case nil:
            Text("所有章节一起改，已合成的句子不用重做。").foregroundStyle(p.text3)
        case .refused(let reason):
            Text(reason).foregroundStyle(p.red)
        case .taken(_, let target):
            Text("这个名字已经属于“\(target)”。如果是同一个人，可以合并：全书“\(character.name)”的台词都归到“\(target)”并用它的声音，“\(character.name)”从角色库去掉。")
                .foregroundStyle(p.amber)
        }
    }

    private func rename() {
        guard !saving, !unchanged else { return }
        saving = true
        Task {
            problem = await model.renameCharacter(character.id, to: name)
            saving = false
            if problem == nil { onClose() }
        }
    }

    /// 合并可能要重新合成，走换声音的同一套预览、费用确认和撤销。
    private func merge(into id: Int64) {
        onClose()
        Task { await model.previewSwitch(.merge(from: character.id, into: id)) }
    }
}
