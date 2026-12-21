// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 设置 · 选角：用哪个 LLM 识别说话人与情绪；OpenAI 兼容接口的地址、模型、API Key 与测试连接。
struct CastingSettings: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    @State private var testing = false
    @State private var testResult: (ok: Bool, text: String)?

    private static let choices: [String?] = [nil, CastingEngineChoice.local.rawValue, CastingEngineChoice.openAI.rawValue]

    var body: some View {
        @Bindable var settings = model.settings
        let r = settings.castingResolution
        SettingsSection(title: "选角引擎", note: "选角会读整本书，识别每句台词是谁说的、带什么情绪。") {
            SettingsRow(title: "引擎", detail: "自动：8 GB 档位配好了 OpenAI 兼容接口时用它，否则用本机模型") {
                SegmentPicker(options: Self.choices, selection: $settings.castingEngine, label: { choice in
                    choice.flatMap(CastingEngineChoice.init(rawValue:))?.title ?? "自动"
                })
            }
            SettingsRow(title: "当前使用", detail: hint(r)) {
                Text(r.label).font(.system(size: 12.5, weight: .medium)).foregroundStyle(r.draftQuality ? p.amber : p.text)
            }
        }
        SettingsSection(title: "OpenAI 兼容接口",
                        note: "选角时会把书的正文（含旁白）分批发往这个地址。每本书第一次发送前会请你确认；地址的协议、主机或端口变了会再问。") {
            SettingsRow(title: "接口地址", detail: "不含 /chat/completions") {
                SettingsTextField(placeholder: "https://…/v1", text: $settings.openAIBaseURL)
            }
            SettingsRow(title: "模型 id") {
                SettingsTextField(placeholder: "模型名", text: $settings.openAIModel)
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

    private func hint(_ r: CastingEngineResolution) -> String {
        if r.draftQuality {
            return "初稿质量：本机内存只够 1.7B 模型，说话人识别会有较多错误。建议配置 OpenAI 兼容接口。"
        }
        if r.choice == .openAI, r.recommended { return "8 GB 档位推荐用 OpenAI 兼容接口" }
        return r.choice == .local ? "全部在本机完成，文字不离开这台电脑" : "文字会发往 \(r.host ?? "")"
    }

    private func test() {
        let settings = model.settings
        let r = CastingEngineResolution(choice: .openAI, localModel: settings.castingResolution.localModel,
                                        baseURL: settings.openAIBaseURL.trimmingCharacters(in: .whitespacesAndNewlines),
                                        model: settings.openAIModel.trimmingCharacters(in: .whitespaces),
                                        recommended: false)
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
