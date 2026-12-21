// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 设置 · 云端引擎：火山引擎语音合成（凭据在钥匙串）、单价、每本书的花费上限、“只用本机”。
struct CloudSettings: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    @State private var endpoint = ""
    @State private var cluster = ""
    @State private var price = ""
    @State private var limit = ""
    @State private var note: String?

    var body: some View {
        @Bindable var settings = model.settings
        SettingsSection(title: "只用本机", note: "打开后云端声音一律不合成，声音列表里也不列；用到云端声音的句子会暂停并提示。") {
            SettingsRow(title: "只用本机", detail: settings.localOnly ? "文字不会离开这台电脑" : "选了云端声音的句子会发往火山引擎") {
                Toggle("", isOn: $settings.localOnly).labelsHidden().toggleStyle(AWSwitchStyle())
                    .onChange(of: settings.localOnly) { _, _ in Task { await model.applyCloudSettings() } }
            }
        }
        SettingsSection(title: "火山引擎", note: "用自己的账号；接口地址按控制台填写。凭据只存在钥匙串里，不写进项目、日志和诊断包。") {
            SettingsRow(title: "接口地址", detail: "HTTP 非流式合成接口的完整地址") {
                SettingsTextField(placeholder: "https://…", text: $endpoint)
            }
            SettingsRow(title: "业务集群", detail: "标准音色一般是 volcano_tts") {
                SettingsTextField(placeholder: "volcano_tts", text: $cluster, width: 160)
            }
            SettingsRow(title: "App ID") {
                SecretField(name: CredentialName.volcAppID, store: model.credentials, width: 190,
                            onChange: { Task { await model.applyCloudSettings() } })
            }
            SettingsRow(title: "Access Token") {
                SecretField(name: CredentialName.volcToken, store: model.credentials, width: 190,
                            onChange: { Task { await model.applyCloudSettings() } })
            }
            SettingsRow(title: "状态") {
                Text(status).font(.system(size: 12.5)).foregroundStyle(settings.cloudUsable(secrets: model.credentials) ? p.green : p.text3)
            }
        }
        SettingsSection(title: "费用", note: "费用按字数估算，以火山引擎账单为准。每本书第一次要花钱前都会先显示预计费用，确认的金额就是这本书可花的额度。") {
            SettingsRow(title: "单价", detail: "元 / 万字符") {
                SettingsTextField(placeholder: "5", text: $price, width: 120)
            }
            SettingsRow(title: "每本书花费上限", detail: "元；必填，不填不会用云端合成。到上限时暂停合成") {
                SettingsTextField(placeholder: "必填，例如 20", text: $limit, width: 120)
            }
            if let book = model.project {
                SettingsRow(title: "本书已花费") { SpendLabel(store: book) }
            }
        }
        HStack {
            if let note { Text(note).font(.system(size: 12)).foregroundStyle(p.red) }
            Spacer()
            Button("保存云端设置") { save() }.buttonStyle(PrimaryButtonStyle())
        }
        .onAppear(perform: load)
        .onSubmit { save() }
        // 关掉设置或切到别的页签时也保存（只在有改动且填得对时写）
        .onDisappear { if dirty { save() } }
    }

    private var status: String {
        let s = model.settings
        if s.localOnly { return "只用本机（已停用云端）" }
        guard s.volcConfigured(secrets: model.credentials) else { return "未配置" }
        return s.cloudSpendLimitMicro == nil ? "还没填每本书花费上限，云端不会合成" : "已配置，可以合成"
    }

    private func load() {
        let s = model.settings
        endpoint = s.volcEndpoint
        cluster = s.volcCluster
        price = Format.yuanExact(micro: s.volcPriceMicro)
        limit = s.cloudSpendLimitMicro.map { Format.yuanExact(micro: $0) } ?? ""
    }

    /// 输入框和已保存的值不一样。
    private var dirty: Bool {
        let s = model.settings
        return endpoint.trimmingCharacters(in: .whitespaces) != s.volcEndpoint
            || cluster.trimmingCharacters(in: .whitespaces) != s.volcCluster
            || Format.micro(yuan: price) != s.volcPriceMicro
            || Format.micro(yuan: limit.trimmingCharacters(in: .whitespaces)) != s.cloudSpendLimitMicro
    }

    private func save() {
        guard let priceMicro = Format.micro(yuan: price), priceMicro > 0 else {
            note = "单价要填大于 0 的数字，例如 5"
            return
        }
        let trimmedLimit = limit.trimmingCharacters(in: .whitespaces)
        let limitMicro = trimmedLimit.isEmpty ? nil : Format.micro(yuan: trimmedLimit)
        if !trimmedLimit.isEmpty, limitMicro == nil {
            note = "花费上限要填数字，例如 20"
            return
        }
        if limitMicro == nil, !endpoint.trimmingCharacters(in: .whitespaces).isEmpty {
            note = "要用云端声音，先填每本书的花费上限"
        } else {
            note = nil
        }
        let s = model.settings
        s.volcEndpoint = endpoint.trimmingCharacters(in: .whitespaces)
        s.volcCluster = cluster.trimmingCharacters(in: .whitespaces).isEmpty ? "volcano_tts" : cluster
        s.volcPriceMicro = priceMicro
        s.cloudSpendLimitMicro = limitMicro
        Task { await model.applyCloudSettings() }
    }
}

/// 本书云端已花费 / 上限。
private struct SpendLabel: View {
    @Environment(\.palette) private var p
    let store: ProjectStore
    @State private var text = "…"

    var body: some View {
        Text(text).font(.system(size: 12.5).monospacedDigit()).foregroundStyle(p.text2)
            .task {
                let info = await store.write { try $0.cloudSpend() }
                guard let info else { return }
                let limit = info.limitMicroYuan.map { " / 上限 \(formatMicroYuan(microYuan: $0))" } ?? ""
                text = formatMicroYuan(microYuan: info.spentMicroYuan) + limit
            }
    }
}
