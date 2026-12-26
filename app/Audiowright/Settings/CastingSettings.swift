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
                            + "但可以手动指定说话人。点“开始选角”后，所选范围的正文（含旁白）和角色名单会直接分批发往这个地址，"
                            + "不再另外确认；书名、作者和文件路径不发送。") {
            SettingsRow(title: "接口地址", detail: settings.castingEndpoint.sendsPlainText
                        ? "此接口使用明文 HTTP，传输内容未加密" : "不含 /chat/completions") {
                SettingsTextField(placeholder: "https://…/v1", text: $settings.openAIBaseURL)
            }
            SettingsRow(title: "模型 id") {
                SettingsTextField(placeholder: "模型名", text: $settings.openAIModel)
            }
            SettingsRow(title: "低推理强度", detail: "默认使用 low，与评测一致。接口明确拒绝该参数时自动回退。关闭后使用服务端默认值") {
                CastingEffortToggle().defaultAppStorage(settings.defaults)
            }
            SettingsRow(title: "同时判几章", detail: "自动为 \(CastingEndpoint.defaultParallel) 章。被限流时自动降为 1 章；下次开始或继续选角时生效") {
                SegmentPicker(options: [nil] + CastingEndpoint.parallelOptions.map(Optional.some),
                              selection: $settings.castingParallel,
                              label: { $0.map { "\($0)" } ?? "自动" })
            }
            SettingsRow(title: "API Key", detail: model.credentials.isStoredInFile(name: CredentialName.openAIKey)
                        ? "存在本机文件里，只有你的账户能读；不需要时可以留空" : "只存在钥匙串里；本机服务不需要时可以留空") {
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
