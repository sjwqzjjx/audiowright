// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 主窗口骨架：左侧整列侧栏 + 当前页面（每页自带页头）。
/// 渲染队列是盖在页面上的抽屉；设置和导入向导是盖在整个窗口上的模态面板（背景变暗虚化）。
struct RootView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p

    private var modalOpen: Bool {
        model.showSettings || model.sheet != nil || model.castingConsentHost != nil || model.costConfirm != nil
    }

    var body: some View {
        @Bindable var state = model
        let _ = model.voiceLibraryVersion
        ZStack {
            HStack(spacing: 0) {
                AppSidebar().zIndex(1)
                Hairline(vertical: true)
                page
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .overlay(alignment: .bottom) { queueDrawer }
                    .overlay(alignment: .top) { banner }
            }
            .blur(radius: modalOpen ? 8 : 0)
            .disabled(modalOpen)
            modals
        }
        .sheet(isPresented: $state.showVoiceStudio) { VoiceStudioView(model: model) }
        .sheet(isPresented: $state.showMixStudio) {
            // 会话在窗口打开时按当时的章节建一次，之后选中的章变了也不重建，未应用的参数不丢。
            if let store = model.project, let chapter = store.selectedChapterID {
                MixStudio(model: model, store: store, chapter: chapter).id(ObjectIdentifier(store))
            }
        }
        .voiceSwitchAlert(model, host: true)
        .task {
            let voices = await Task.detached { (try? VoiceVault.shared.list()) ?? [] }.value
            VoiceCatalog.update(voices)
            model.voiceLibraryVersion += 1
        }
        .background(BackdropGlow())
        .ignoresSafeArea(edges: .top)
        .focusEffectDisabled()
        .foregroundStyle(p.text)
        .tint(p.accent)
        .animation(.spring(duration: 0.35), value: model.showQueue)
        .animation(.spring(duration: 0.35), value: model.showInspector)
        .animation(.spring(duration: 0.3), value: model.railExpanded)
        .animation(.easeOut(duration: 0.2), value: model.showSettings)
        .animation(.easeOut(duration: 0.2), value: model.sheet)
        .animation(.easeInOut(duration: 0.2), value: model.nav)
    }

    @ViewBuilder private var page: some View {
        switch model.nav {
        case .shelf: ShelfView()
        case .studio:
            if let store = model.project {
                StudioView(store: store)
            } else {
                EmptyProjectView()
            }
        }
    }

    @ViewBuilder private var modals: some View {
        if model.showSettings {
            ModalLayer(tapToClose: true, onClose: { model.showSettings = false }) {
                SettingsPanel()
            }
        } else if model.sheet == .importBook, let store = model.importStore {
            ModalLayer(onClose: { model.closeImport() }) {
                ImportWizard(store: store)
            }
        } else if model.sheet == .export, let exporter = model.exporter {
            ModalLayer(onClose: { model.closeExport() }) {
                ExportSheet(exporter: exporter)
            }
        } else if let host = model.castingConsentHost {
            ModalLayer(onClose: { model.declineCastingConsent() }) { CastingConsentModal(host: host) }
        } else if let estimate = model.costConfirm {
            ModalLayer(onClose: { model.costConfirm = nil }) { CostConfirmModal(estimate: estimate) }
        }
    }

    @ViewBuilder private var banner: some View {
        if let text = model.banner {
            NoticeBanner(text: text) { model.banner = nil }
                .shadow(color: .black.opacity(p.isDark ? 0.4 : 0.1), radius: 12, y: 4)
                .frame(maxWidth: 640)
            .padding(.top, Metrics.headerHeight + 4)
            .transition(.move(edge: .top).combined(with: .opacity))
        }
    }

    /// 渲染队列抽屉：盖在页面上方，点遮罩或按 Esc 收起。
    @ViewBuilder private var queueDrawer: some View {
        if model.showQueue {
            ZStack(alignment: .bottom) {
                Color.black.opacity(p.isDark ? 0.35 : 0.12)
                    .contentShape(Rectangle())
                    .onTapGesture { model.showQueue = false }
                    .transition(.opacity)
                QueuePanel()
                    .background(RoundedRectangle(cornerRadius: 14).fill(p.elevated))
                    .padding(.horizontal, 14)
                    .padding(.bottom, 12)
                    .transition(.move(edge: .bottom).combined(with: .opacity))
            }
            .background {
                Button("收起队列") { model.showQueue = false }
                    .keyboardShortcut(.cancelAction).opacity(0).frame(width: 0, height: 0)
            }
        }
    }
}

/// 背景：底色；有光晕的配色再叠两团极淡的光晕（炭灰、墨白没有）。
struct BackdropGlow: View {
    @Environment(\.palette) private var p

    var body: some View {
        ZStack {
            p.base
            if p.hasGlow {
                RadialGradient(colors: [p.glowA, .clear], center: .topLeading, startRadius: 0, endRadius: 720)
                RadialGradient(colors: [p.glowB, .clear], center: .bottomTrailing, startRadius: 0, endRadius: 640)
            }
        }
        .ignoresSafeArea()
    }
}

/// 中文提示横幅（窗口顶部、制作页顶部共用），右侧可关闭。
struct NoticeBanner: View {
    @Environment(\.palette) private var p
    let text: String
    let onClose: () -> Void

    var body: some View {
        HStack(spacing: 10) {
            AWIcon("status-needs-review", size: 15).foregroundStyle(p.amber)
            Text(text).font(.system(size: 12.5)).lineLimit(2).textSelection(.enabled)
            Spacer(minLength: 8)
            Button(action: onClose) { Image(systemName: "xmark").font(.system(size: 10, weight: .bold)) }
                .buttonStyle(.plain).foregroundStyle(p.text3).help("关闭提示")
        }
        .padding(.horizontal, 14).padding(.vertical, 10)
        .background(RoundedRectangle(cornerRadius: 10).fill(p.elevated))
        .overlay(RoundedRectangle(cornerRadius: 10).strokeBorder(p.amber.opacity(0.4)))
    }
}
