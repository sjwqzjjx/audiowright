// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 设置 · 选角：选角用的 OpenAI 兼容接口（地址、模型、API Key）与测试连接。
struct CastingSettings: View {
    @Environment(AppModel.self) private var model
    @State private var testing = false
    @State private var testResult: (ok: Bool, text: String)?

    var body: some View {
        @Bindable var settings = model.settings
        SettingsSection(title: "OpenAI 兼容接口",
                        note: "选角会读指定章节或全书，识别每句台词是谁说的、带什么情绪，由这里配置的接口完成；没配好时多人演播不能自动选角，"
                            + "但可以手动指定说话人。选角时会把书的正文（含旁白）分批发往这个地址，每本书第一次发送前会请你确认；"
                            + "地址或模型变了会再问。") {
            SettingsRow(title: "接口地址", detail: "不含 /chat/completions") {
                SettingsTextField(placeholder: "https://…/v1", text: $settings.openAIBaseURL)
            }
            SettingsRow(title: "模型 id") {
                SettingsTextField(placeholder: "模型名", text: $settings.openAIModel)
            }
            SettingsRow(title: "低推理强度", detail: "默认使用 low，与评测一致。接口明确拒绝该参数时自动回退。关闭后使用服务端默认值") {
                CastingEffortToggle().defaultAppStorage(settings.defaults)
            }
            SettingsRow(title: "API Key", detail: "只存在钥匙串里；本机服务不需要时可以留空") {
                SecretField(name: CredentialName.openAIKey, store: model.credentials, width: 190)
            }
            SettingsRow(title: "连接", detail: testResult?.text
                        ?? (settings.openAIConfigured ? "发一个极小的请求，看地址、模型和 Key 能不能用" : "先填好接口地址和模型 id")) {
                Button(testing ? "测试中…" : "测试连接", action: test).buttonStyle(GhostButtonStyle())
                    .disabled(testing || !settings.openAIConfigured)
            }
        }
    }

    private func test() {
        let r = model.settings.castingEndpoint
        testing = true
        testResult = nil
        Task {
            do {
                let engine = try model.makeCastingEngine(r)
                if let failure = await CastingEngineFactory.probe(engine) {
                    testResult = (false, "连接失败：\(failure)")
                } else {
                    testResult = (true, "连接正常（\(r.host ?? "")）")
                }
            } catch {
                testResult = (false, CoreErrorText.message(error))
            }
            testing = false
        }
    }
}

private struct CastingEffortToggle: View {
    @AppStorage(AppSettings.castingLowEffortKey) private var lowEffort = true

    var body: some View {
        Toggle("低推理强度", isOn: $lowEffort).labelsHidden().toggleStyle(.switch)
    }
}
