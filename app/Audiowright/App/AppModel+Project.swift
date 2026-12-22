// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

/// 打开 / 关闭项目、导入、渲染设置改变。
extension AppModel {
    func open(recent: RecentProject) async {
        guard let url = recents.resolve(recent) else {
            banner = "找不到《\(recent.title)》（外置盘未连接？或者项目被移走了）"
            return
        }
        await open(url: url)
    }

    /// 打开项目：先停掉旧项目的渲染器，再打开、记入书架、启动渲染器（排当前章）。
    /// holdRendering：渲染器启动即暂停（多人演播导入后先选角）。
    func open(url: URL, holdRendering: Bool = false) async {
        guard !isOpening else { return }
        isOpening = true
        defer { isOpening = false }
        await closeProject()
        do {
            let store = try await ProjectStore.open(url: url)
            project = store
            recents.record(summary: store.summary, at: url)
            currentRecentID = recents.items.first { $0.path == url.standardizedFileURL.path }?.id
            go(.studio)
            banner = nil
            let limited = await applySpendLimit(to: store)
            await startRenderer(for: store, paused: holdRendering, spendLimitWritten: limited)
            makePlayer(for: store)
            await attachCasting(to: store)
        } catch {
            banner = CoreErrorText.message(error)
        }
    }

    private func startRenderer(for store: ProjectStore, paused: Bool, spendLimitWritten: Bool) async {
        let controller = RenderController(store: store, engine: makeEngine(), profile: settings.renderProfile,
                                          cloud: cloudOptions(spendLimitWritten: spendLimitWritten), secrets: credentials)
        renderer = controller
        controller.queueVisible = showQueue
        if paused { controller.waitForCastingReview() }
        // 启动失败写进 controller.lastError，制作页顶部横幅显示，并提供“重试连接”
        await controller.start()
    }

    /// 关闭当前项目：停渲染器，把进度记回书架。
    func closeProject() async {
        if let store = project, let id = currentRecentID {
            recents.update(id: id, progress: store.bookFraction, lastChapterTitle: store.selectedChapter?.displayTitle)
        }
        closeExport()
        preview.stop()
        let closing = casting
        casting = nil
        castingConsentHost = nil
        activeCastingEndpoint = nil
        awaitingCastingApply = false
        await closing?.shutdown()
        costConfirm = nil
        player?.shutdown()
        player = nil
        nowPlaying.detach()
        await renderer?.shutdown()
        renderer = nil
        project = nil
        currentRecentID = nil
        showQueue = false
        // 只清掉显示的统计；关闭项目时不自动清理缓存
        cacheCleanup.reset()
    }

    /// 切到某章：读第一页，告诉渲染器当前章（只聚焦，不入队）。
    /// 只有用户明确“渲染本章 / 整卷 / 生成有声书”才排进队列；切章不会自动重试失败句。
    /// 用户切到别的章时停止播放；播放器章末自动换章时（fromPlayer）不停。
    func selectChapter(_ id: Int64, fromPlayer: Bool = false) async {
        guard let store = project else { return }
        if !fromPlayer, let player, player.isActive, player.chapterID != id { player.stop() }
        await store.selectChapter(id)
        guard project === store else { return }
        renderer?.focus(chapter: id)
        if let recent = currentRecentID {
            recents.update(id: recent, progress: store.bookFraction, lastChapterTitle: store.selectedChapter?.displayTitle)
        }
    }

    /// 改完一句文字后：句子变成待合成 / 过时，唤醒渲染器重新聚焦当前章。
    func afterEdit() {
        // 暂停 / 待审核的选角：改过正文的章要重新选角（新开朗读的章由面板阶段变化时刷新），面板跟着更新
        if let casting, casting.phase != .idle, !casting.isRunning { Task { await casting.refreshRedoChapters() } }
        guard let chapter = project?.selectedChapterID else { return }
        renderer?.focus(chapter: chapter)
    }

    /// 换旁白声音：写进项目，已合成的句子过时，重启渲染器。
    func setVoice(_ id: String) async {
        guard let store = project, store.voiceID != id else { return }
        guard let renderer else {
            _ = await store.setVoice(id)
            return
        }
        await renderer.changeVoice(id)
    }

    /// 推理设置（内存上限、通道数、模型目录）改了：推给服务、按新档位重启渲染器。
    func applyRenderSettings() async {
        configBox.value = settings.serviceConfig
        if let client {
            do {
                _ = try await client.reconfigure()
            } catch {
                banner = "推理服务没有接受新设置：\(CoreErrorText.message(error))"
            }
            await engine.refresh(client: client)
        }
        // 连续改设置时渲染器只按最后一次的值重启（RenderController 串行合并）
        await renderer?.apply(profile: settings.renderProfile)
    }

    // MARK: - 导入

    /// 打开导入向导；带文件时直接开始解析。
    func beginImport(files: [URL] = []) {
        let store = ImportStore(projectsDirectory: settings.projectsDirectory)
        importStore = store
        sheet = .importBook
        if let first = files.first {
            Task { await store.open(first) }
        }
    }

    /// 建项目完成：关掉向导、打开新项目。
    /// 多人演播：渲染器先暂停，自动开始选角（OpenAI 兼容先走发送确认）；审核应用后再整书合成（费用确认照常）。
    func finishImport(_ summary: ProjectSummary, narration: NarrationMode = .single) async {
        sheet = nil
        importStore = nil
        let multi = narration == .multi
        await open(url: URL(fileURLWithPath: summary.path, isDirectory: true), holdRendering: multi)
        guard multi, project != nil else { return }
        awaitingCastingApply = true
        inspectorTab = .casting
        await beginCasting()
    }

    func closeImport() {
        importStore?.cancel()
        sheet = nil
        importStore = nil
    }
}
