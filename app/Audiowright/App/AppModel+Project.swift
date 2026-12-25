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

    /// 打开项目：先停掉旧项目的渲染器，再打开、记入书架、启动渲染器（只接着做没做完的队列）。
    /// holdRendering：渲染器启动即暂停（多人演播导入后等用户操作）。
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
            await restoreSounds(for: store)
            makePlayer(for: store)
            await attachCasting(to: store)
        } catch {
            banner = CoreErrorText.message(error)
        }
    }

    /// 界面上的“重试”。外置盘断开过之后，旧的数据库连接接回也不能用，要重新打开工程；其余情况接着渲染。
    func retryRendering() async {
        guard let renderer, let store = project, !isOpening else { return }
        guard case .storageUnavailable = renderer.state, renderer.needsReopen else {
            return await renderer.retryConnection()
        }
        let url = store.url
        let database = url.appendingPathComponent("project.sqlite").path
        // 断开的网络盘上查文件可能卡住，放后台；还没接回就保留当前工程和提示
        let exists = await Task.detached { FileManager.default.fileExists(atPath: database) }.value
        guard project === store, !isOpening else { return }
        guard exists else {
            banner = "还找不到这个工程：请把外置盘接回原来的位置，再点“重试”"
            return
        }
        await reopen(url: url, chapter: store.selectedChapterID)
    }

    private func reopen(url: URL, chapter: Int64?) async {
        let awaiting = awaitingCastingApply
        let pausedAfterImport = renderer?.pausedAfterImport == true
        let queue = showQueue
        for attempt in 1...Self.reopenAttempts {
            await open(url: url, holdRendering: awaiting || pausedAfterImport)
            if project != nil { break }
            // 旧连接还有后台查询没收尾时会打不开，稍等再试
            if attempt < Self.reopenAttempts { try? await Task.sleep(for: .milliseconds(300)) }
        }
        guard let store = project else { return }
        awaitingCastingApply = awaiting
        if pausedAfterImport { renderer?.pauseAfterImport() }
        showQueue = queue
        if let chapter, chapter != store.selectedChapterID, store.chapters.contains(where: { $0.id == chapter }) {
            await selectChapter(chapter)
        }
    }

    private static let reopenAttempts = 10

    /// 分享来的副本可能没带内置音效，播放前补齐。补不了的音轨由混音窗口提示缺素材，不挡打开。
    private func restoreSounds(for store: ProjectStore) async {
        let project = store.project
        guard let used = try? await Task.detached(operation: {
            Set(try VoiceProjectShare.soundReferences(in: project))
        }).value, !used.isEmpty else { return }
        do { _ = try await SoundLibrary.shared.restoreBuiltins(projectURL: store.url, references: used) }
        catch { banner = "内置音效没有补齐：\(CoreErrorText.message(error))" }
    }

    private func startRenderer(for store: ProjectStore, paused: Bool, spendLimitWritten: Bool) async {
        let controller = RenderController(store: store, engine: makeEngine(), profile: settings.renderProfile,
                                          cloud: cloudOptions(spendLimitWritten: spendLimitWritten), secrets: credentials)
        controller.keepReadyAudio = settings.keepReadyAudio
        controller.restoreSettings = { [weak self] in await self?.restoreVoiceSettings($0) }
        renderer = controller
        controller.queueList.isVisible = showQueue
        if paused { controller.waitForCastingReview() }
        // 启动失败写进 controller.lastError，制作页顶部横幅显示，并提供“重试连接”
        await controller.start()
    }

    /// 关闭当前项目：停渲染器，把进度记回书架。
    func closeProject() async {
        mixSession?.cancellation?.cancel()
        mixSession = nil
        mixExit = nil
        if let store = project, let id = currentRecentID {
            recents.update(id: id, progress: store.bookFraction, lastChapterTitle: store.selectedChapter?.displayTitle)
        }
        pendingVoiceSwitch = nil
        lastVoiceSwitch = nil
        closeExport()
        preview.stop()
        let closing = casting
        casting = nil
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

    /// 切到某章：读第一页，告诉渲染器当前章（已排队时优先做它）。切章本身不合成：
    /// 只有用户明确“渲染本章 / 整卷 / 生成有声书”或播放、试听才合成。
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

    /// 改完一句文字后：合成过的章重新合成改动的句子；没要求合成过的章不会因此开始。
    func afterEdit() {
        // 暂停 / 待审核的选角：改过正文的章要重新选角（新开朗读的章由面板阶段变化时刷新），面板跟着更新
        if let casting, casting.phase != .idle, !casting.isRunning { Task { await casting.refreshRedoChapters() } }
        guard let chapter = project?.selectedChapterID else { return }
        renderer?.chapterEdited(chapter)
    }

    /// 换旁白声音：写进项目，已合成的句子过时，重启渲染器。
    func setVoice(_ id: String) async {
        guard let store = project, store.voiceID != id else { return }
        guard let renderer else {
            _ = await store.setVoice(id)
            return
        }
        await renderer.changeVoice(id)
        guard project === store else { return }
        afterEdit()
    }

    /// 声音库跟着项目目录走。没搬成就不改设置，两者始终一致。
    func changeProjectsDirectory(to url: URL, vault: VoiceVault = .shared) async {
        guard !movingVoices else { return }
        movingVoices = true
        projectsNotice = nil
        defer { movingVoices = false }
        do {
            let result = try await Task.detached { try vault.relocate(to: VoiceVault.location(in: url)) }.value
            settings.projectsDirectory = url
            projectsNotice = result.notice
        } catch {
            projectsNotice = "项目目录没有更改，声音库搬不过去：\(error.localizedDescription)"
            return
        }
        do { try await voiceStudio.refresh() } catch {
            projectsNotice = "声音库读取失败：\(error.localizedDescription)"
        }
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
        // 换了模型：要求合成过的当前章按新模型重做
        if let chapter = project?.selectedChapterID { renderer?.chapterEdited(chapter) }
    }

    // MARK: - 导入

    /// 打开导入向导；带文件时直接开始解析。导入完会换书，先处理未应用的混音修改。
    func beginImport(files: [URL] = []) {
        guard !blockedByRecording() else { return }
        leaveMix { [self] in showImport(files: files) }
    }

    private func showImport(files: [URL]) {
        let store = ImportStore(projectsDirectory: settings.projectsDirectory)
        importStore = store
        sheet = .importBook
        if let first = files.first {
            Task { await store.open(first) }
        }
    }

    /// 建项目完成：关掉向导、打开新项目。
    /// 多人演播：直接进制作页，不发送正文，也不合成；用户在“选角”页开始选角，
    /// 审核应用后再整书合成（费用确认照常），或点“继续渲染”先用书的声音合成。
    func finishImport(_ summary: ProjectSummary, narration: NarrationMode = .single) async {
        sheet = nil
        importStore = nil
        let multi = narration == .multi
        await open(url: URL(fileURLWithPath: summary.path, isDirectory: true), holdRendering: multi)
        guard let store = project else { return }
        guard multi else {
            // 单人朗读：“开始制作”就是要求合成，从当前章开始
            if let chapter = store.selectedChapterID { await renderer?.enqueueChapter(chapter) }
            return
        }
        renderer?.pauseAfterImport()
        inspectorTab = .casting
    }

    func closeImport() {
        importStore?.cancel()
        sheet = nil
        importStore = nil
    }
}
