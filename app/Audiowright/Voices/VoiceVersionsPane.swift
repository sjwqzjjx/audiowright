// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import AWInference
import SwiftUI

struct VoiceVersionsPane: View {
    let studio: VoiceStudio
    private var model: AppModel { studio.model }
    @State private var manifest: RenderManifest?
    @State private var degraded: [Int64] = []
    @State private var confirm = false

    var body: some View {
        let profile = model.renderer?.profile ?? model.settings.renderProfile
        Text("模型与成品").font(.title3.bold())
        Text("预设  \(profile.presetKey)\n克隆  \(profile.cloneKey)").font(.callout.monospaced()).textSelection(.enabled)
        Text("新句优先按设置选择模型。可保留已有成品，或确认影响范围后按新版本重算。").foregroundStyle(.secondary)
        HStack {
            Button(model.settings.preferSmall ? "恢复按内存选择" : "切到轻量 0.6B") {
                Task { await model.previewSettings { $0.preferSmall.toggle() } }
            }
            Button("撤销上次切换") { Task { await model.undoVoiceSwitch() } }
                .disabled(model.lastVoiceSwitch == nil || model.switchingVoice)
        }
        if let store = model.project {
            Divider()
            Text("降级成品 · \(degraded.count) 句").font(.headline)
            Text("只统计请求 1.7B、实际由 0.6B 完成的句子。升级不改变其他句子，不请求云端。")
            HStack {
                Button("刷新") { Task { await refresh(store, profile) } }
                Button("仅升级降级句…") { confirm = true }.disabled(degraded.isEmpty || model.switchingVoice)
            }
            .alert("重新合成 \(degraded.count) 句？", isPresented: $confirm) {
                Button("升级") { upgrade(store, profile) }
                Button("取消", role: .cancel) {}
            } message: { Text("替换这些句子的当前成品。如仍缺少高档模型，请先安装或切换目录。") }
            Divider()
            Text("制作页当前句的成品清单").font(.headline)
            if let manifest {
                Grid(alignment: .leading, verticalSpacing: 8) {
                    GridRow { Text("声音"); Text("\(VoiceCatalog.option(manifest.voiceId).name) · 第 \(manifest.voiceRevision) 版") }
                    GridRow { Text("目标"); Text(manifest.modelProfile) }
                    GridRow { Text("实际"); Text(manifest.modelId) }
                    GridRow { Text("指令"); Text(manifest.style ?? "无") }
                    GridRow { Text("语言与种子"); Text("\(manifest.language) · \(String(manifest.seed))") }
                    if let fingerprint = manifest.referenceFingerprint {
                        GridRow { Text("参考指纹"); Text(fingerprint) }
                    }
                }.textSelection(.enabled)
            } else {
                Text("请在制作页选择已生成的句子。旧版成品可能没有清单。").foregroundStyle(.secondary)
            }
            Color.clear.frame(height: 1).task(id: profile.presetKey + profile.cloneKey) { await refresh(store, profile) }
        }
    }

    private func refresh(_ store: ProjectStore, _ profile: RenderProfile) async {
        let id = store.selectedSegmentID
        if let result = await store.write({ project in
            let ids = try project.degradedIds(modelProfile: profile.presetKey) + project.degradedIds(modelProfile: profile.cloneKey)
            return (ids, try id.flatMap { try project.renderManifest(segmentId: $0) })
        }) { (degraded, manifest) = result }
    }

    private func upgrade(_ store: ProjectStore, _ profile: RenderProfile) {
        guard let renderer = model.renderer else { return }
        let expected = degraded
        let catalog = ModelCatalog(root: studio.root)
        studio.run("正在核对降级句…") {
            // 外置盘可能没有响应：限时读取，并放在暂停渲染之前，这一步随时可以取消。
            let installed = try await BlockingIO.run {
                (preset: catalog.find(profile.modelID) != nil, clone: catalog.find(profile.base) != nil)
            }
            studio.cancellable = false
            let ok = await renderer.changeBindings {
                guard renderer.profile == profile else { throw StudioFailure("模型已切换，请刷新。") }
                let project = store.project
                try await Task.detached {
                    let preset = try project.degradedIds(modelProfile: profile.presetKey)
                    let clone = try project.degradedIds(modelProfile: profile.cloneKey)
                    guard preset + clone == expected else { throw StudioFailure("成品已改变，请刷新后重试。") }
                    guard (preset.isEmpty || installed.preset),
                          (clone.isEmpty || installed.clone) else {
                        throw StudioFailure("请先安装对应的 1.7B 模型。")
                    }
                    _ = try project.markDegradedStale(modelProfile: profile.presetKey)
                    _ = try project.markDegradedStale(modelProfile: profile.cloneKey)
                }.value
                return nil
            }
            guard ok else { throw StudioFailure(store.banner ?? "未能升级。") }
            renderer.enqueuePreview(expected)
            studio.message = "已排队 \(expected.count) 句。"
            await refresh(store, profile)
        }
    }
}
