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
    func open(url: URL) async {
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
            await startRenderer(for: store)
        } catch {
            banner = CoreErrorText.message(error)
        }
    }

    private func startRenderer(for store: ProjectStore) async {
        let controller = RenderController(store: store, engine: makeEngine(), profile: settings.renderProfile)
        renderer = controller
        do {
            try await controller.start()
        } catch {
            banner = "渲染器没有启动：\(CoreErrorText.message(error))"
        }
    }

    /// 关闭当前项目：停渲染器，把进度记回书架。
    func closeProject() async {
        if let store = project, let id = currentRecentID {
            recents.update(id: id, progress: store.bookFraction, lastChapterTitle: store.selectedChapter?.displayTitle)
        }
        await renderer?.shutdown()
        renderer = nil
        project = nil
        currentRecentID = nil
        showQueue = false
    }

    /// 切到某章：读第一页、告诉渲染器当前章，并把这一章排进队列（默认只渲染当前章）。
    func selectChapter(_ id: Int64) async {
        guard let store = project else { return }
        await store.selectChapter(id)
        renderer?.focus(chapter: id)
        await renderer?.enqueueChapter(id)
        if let recent = currentRecentID {
            recents.update(id: recent, progress: store.bookFraction, lastChapterTitle: store.selectedChapter?.displayTitle)
        }
    }

    /// 改完一句文字后：句子变成待合成，把这一章重新排队。
    func afterEdit() async {
        guard let chapter = project?.selectedChapterID else { return }
        await renderer?.enqueueChapter(chapter)
    }

    /// 换旁白声音：写进项目，已合成的句子过时，重启渲染器。
    func setVoice(_ id: String) async {
        guard let store = project, store.voiceID != id else { return }
        guard let renderer else {
            _ = await store.setVoice(id)
            return
        }
        do {
            _ = try await renderer.changeVoice(id)
        } catch {
            banner = "渲染器重启失败：\(CoreErrorText.message(error))"
        }
    }

    /// 推理设置（内存上限、通道数、模型目录）改了：推给服务、按新档位重启渲染器。
    func applyRenderSettings() async {
        configBox.value = settings.serviceConfig
        if let client {
            _ = try? await client.reconfigure()
            await engine.refresh(client: client)
        }
        let profile = settings.renderProfile
        guard let renderer, renderer.profile != profile else { return }
        await restartRenderer(profile: profile)
    }

    private func restartRenderer(profile: RenderProfile?) async {
        guard let renderer else { return }
        do {
            try await renderer.restart(profile: profile)
        } catch {
            banner = "渲染器重启失败：\(CoreErrorText.message(error))"
        }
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
    func finishImport(_ summary: ProjectSummary) async {
        sheet = nil
        importStore = nil
        await open(url: URL(fileURLWithPath: summary.path, isDirectory: true))
    }

    func closeImport() {
        importStore?.cancel()
        sheet = nil
        importStore = nil
    }
}
