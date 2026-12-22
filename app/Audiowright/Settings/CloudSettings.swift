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
        if let book = model.project {
            CloudUsage(store: book).id(ObjectIdentifier(book))
        }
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

/// 只在费用页可见时采样。项目切换后销毁旧的视图状态和确认框。
private struct CloudUsage: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    @State private var usage: CloudUsageModel

    init(store: ProjectStore) { _usage = State(initialValue: CloudUsageModel(store: store)) }

    var body: some View {
        SettingsSection(title: "本书云端用量", note: "花费和待核账记录随项目保存。主动取消、换一版或停止时已发出的请求按已发出计入花费，不用核账；只有超时、断线等结果不明的请求才进待核账。请求统计从本次渲染器启动开始，耗时按请求累加。") {
            SettingsRow(title: "本书已花费") {
                if let spend = usage.spend {
                    let limit = spend.limitMicroYuan.map { " / 上限 " + money($0) } ?? ""
                    Text(money(spend.spentMicroYuan) + limit)
                } else {
                    Text("暂未读取")
                }
            }
            if let m = usage.metrics {
                SettingsRow(title: "本次合成", detail: "逻辑调用 \(m.logicalCalls) 次，重试 \(m.retries) 次，当前并发上限 \(m.concurrency)") {
                    Text("HTTP \(m.httpRequests) 次 · \(m.requestChars) 字符")
                }
                SettingsRow(title: "累计耗时", detail: "尝试 \(m.attemptMs) 毫秒，等待重试 \(m.retryWaitMs) 毫秒") {
                    Text("HTTP \(m.httpMs) 毫秒")
                }
                SettingsRow(title: "在途预留", detail: "另有 \(m.unknownRequests) 笔计费未决，预计 \(money(m.unknownMicroYuan))") {
                    Text(money(m.reservedMicroYuan))
                }
            }
            if usage.readFailed { Text("暂时无法读取本书账单").foregroundStyle(p.red) }
            if let warning = usage.warning { Text(warning).foregroundStyle(p.red) }
            if !usage.pending.isEmpty {
                Divider()
                Text(CloudUsageModel.pendingNote)
                    .foregroundStyle(p.text2).fixedSize(horizontal: false, vertical: true)
                ForEach(usage.pending, id: \.id) { item in
                    VStack(alignment: .leading, spacing: 4) {
                        SettingsRow(title: description(item), detail: item.charged ? "音频未保存，已入账" : "计费未决") {
                            Button("核账…") { usage.selected = item }
                                .buttonStyle(GhostButtonStyle()).disabled(usage.updating)
                        }
                        Text(verbatim: "请求编号  " + item.id)
                            .font(.system(size: 11, design: .monospaced)).foregroundStyle(p.text3)
                            .textSelection(.enabled)
                    }
                }
            }
        }
        .font(.system(size: 12.5).monospacedDigit())
        .task(id: usage.revision) {
            while !Task.isCancelled, model.project === usage.store {
                await usage.refresh(model: model)
                try? await Task.sleep(for: .seconds(2))
            }
        }
        .alert("已核对这笔服务账单？", isPresented: Binding(
            get: { usage.selected != nil }, set: { if !$0 { usage.selected = nil } }
        ), presenting: usage.selected) { item in
            if item.charged {
                Button("确认已入账并解锁") { resolve(item, charged: true) }
            } else {
                Button("已扣款，记账并解锁") { resolve(item, charged: true) }
                Button("未扣款，解锁") { resolve(item, charged: false) }
            }
            Button("暂不处理", role: .cancel) {}
        } message: { item in
            Text(description(item) + "，请求号末八位 " + String(item.id.suffix(8)) + (item.charged ? "。已计入花费，不会重复记账。" : "。已扣款时按原估算金额记账。")
                 + "解锁后如需合成，请重新排队。")
        }
    }

    private func money(_ micro: UInt64) -> String { "¥" + Format.yuanExact(micro: micro) }

    private func description(_ item: CloudChargeInfo) -> String {
        let date = Date(timeIntervalSince1970: TimeInterval(item.createdAt))
        return "\(date.formatted(date: .numeric, time: .standard)) · \(item.chars) 字符 · \(money(item.microYuan))"
    }

    private func resolve(_ item: CloudChargeInfo, charged: Bool) {
        Task { await usage.resolve(item, charged: charged, model: model) }
    }
}
