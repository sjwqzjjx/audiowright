// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 导入向导最后一步的“单人朗读 / 多人演播”二选一，下面一行写推荐理由和选角引擎的说明。
struct NarrationChoice: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let store: ImportStore

    var body: some View {
        LabeledField(label: "朗读方式（之后可在检查器里切换）") {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 10) {
                    card(.single, title: "单人朗读", detail: "全书一个声音，不带情绪；建好就开始合成")
                    card(.multi, title: "多人演播", detail: "自动选角，按角色配声音、带情绪")
                }
                if let advice = store.advice {
                    HStack(spacing: 6) {
                        AWIcon("status-needs-review", size: 12).foregroundStyle(p.text3)
                        Text(advice.reason).font(.system(size: 11.5)).foregroundStyle(p.text2)
                    }
                }
                if store.narrationMode == .multi {
                    Text(engineNote).font(.system(size: 11.5))
                        .foregroundStyle(model.settings.castingResolution.draftQuality ? p.amber : p.text3)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
    }

    /// 多人演播时用哪个选角引擎。
    private var engineNote: String {
        let r = model.settings.castingResolution
        if r.choice == .openAI {
            return "选角用 \(r.label)：开始前会先请你确认把正文发往 \(r.host ?? "该地址")。"
        }
        if r.draftQuality {
            return "选角用本机 Qwen3 1.7B，是初稿质量，识别会有较多错误；可在设置 › 选角里配置 OpenAI 兼容接口。"
        }
        return "选角用 \(r.label)，全部在本机完成。选角期间暂停合成。"
    }

    private func card(_ mode: NarrationMode, title: String, detail: String) -> some View {
        let selected = store.narrationMode == mode
        let recommended = store.advice?.mode == mode
        return HStack(alignment: .top, spacing: 10) {
            Image(systemName: selected ? "largecircle.fill.circle" : "circle")
                .foregroundStyle(selected ? p.selText : p.text3).font(.system(size: 14))
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    Text(title).font(.system(size: 13.5, weight: .semibold))
                    if recommended {
                        Text("推荐").font(.system(size: 10.5, weight: .semibold)).foregroundStyle(p.amber)
                            .padding(.horizontal, 6).padding(.vertical, 1)
                            .background(Capsule().fill(p.amber.opacity(0.14)))
                    }
                }
                Text(detail).font(.system(size: 11.5)).foregroundStyle(p.text2).lineLimit(2)
            }
            Spacer(minLength: 0)
        }
        .padding(10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: 11).fill(selected ? p.selFill : p.card))
        .overlay(RoundedRectangle(cornerRadius: 11)
            .strokeBorder(selected ? p.selText.opacity(0.5) : p.line, lineWidth: selected ? 1.5 : 1))
        .contentShape(Rectangle())
        .onTapGesture { store.chooseNarration(mode) }
        .accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
    }
}
