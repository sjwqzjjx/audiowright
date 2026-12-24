// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

/// 界面冒烟（--ui-smoke=<页面>）：在临时目录现建示例书，直接打开对应页面，方便逐页截图。
/// 不写用户偏好、不碰用户的书架。
@MainActor
enum SmokeFixture {
    static let directory = FileManager.default.temporaryDirectory
        .appendingPathComponent("aw-smoke-\(ProcessInfo.processInfo.processIdentifier)", isDirectory: true)

    static func apply(_ page: SmokePage, to model: AppModel, launch: LaunchOptions) async {
        try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let profile = model.settings.renderProfile
        model.engine.state = .ready(model: profile.modelName, lanes: profile.lanes)  // 假引擎：直接显示就绪
        switch page {
        case .shelf, .shelfList:
            await makeShelf(model)
            model.shelfLayout = page == .shelfList ? .list : .grid
            model.go(.shelf)
        case .empty:
            model.go(.studio)
        case .import1:
            model.beginImport()
        case .import2, .import3, .importProgress, .importMulti, .importCasting:
            await openImport(page, model)
        case .studio, .studioFlat, .drawer, .queue, .settings, .play, .buffering, .skip, .pending, .cache, .cacheDone, .storageError:
            await openStudio(page, model, launch: launch)
        case .castingEmpty, .castingRunning, .castingReview, .speakers, .emotionDisabled, .costConfirm, .consent,
             .stalled, .cloudBlocked, .spendConfirm, .castingRoles:
            await openCasting(page, model)
        case .export, .exportProgress, .exportDone, .exportFailed, .exportLimit:
            await openExport(page, model)
        }
    }

    // MARK: - 书架

    private static func makeShelf(_ model: AppModel) async {
        let books: [(String, String, Double, String?)] = [
            ("青崖录", SmokeBooks.volumes, 0.04, "卷一 · 第三章 白露"),
            ("夜行者", SmokeBooks.flat, 0.63, "第二章 雨夜"),
            ("The Raven", SmokeBooks.english, 1, "Chapter 1"),
            ("旧稿", SmokeBooks.flat, 0.2, nil),
        ]
        for (i, book) in books.enumerated() {
            guard let (url, summary) = await create(book.0, text: book.1) else { continue }
            model.recents.record(summary: summary, at: url, now: Date().addingTimeInterval(Double(-i) * 4000))
            if let id = model.recents.items.first(where: { $0.title == summary.title })?.id {
                model.recents.update(id: id, progress: book.2, lastChapterTitle: book.3)
            }
            if book.0 == "旧稿" { try? FileManager.default.removeItem(at: url) }  // 模拟外置盘没插
        }
    }

    // MARK: - 导入向导

    private static func openImport(_ page: SmokePage, _ model: AppModel) async {
        let file = directory.appendingPathComponent("青崖录.txt")
        try? SmokeBooks.volumes.write(to: file, atomically: true, encoding: .utf8)
        model.beginImport()
        guard let store = model.importStore else { return }
        await store.open(file)
        switch page {
        case .import2:
            store.selectedNodeID = store.preview?.nodes.first { $0.kind == .chapter && $0.title.contains("第二章") }?.id
        case .import3:
            await store.prepareNarrationChoice()
            store.step = 2
        case .importMulti:
            await store.prepareNarrationChoice()
            store.chooseNarration(.multi)
            store.step = 2
        case .importCasting:
            // 多人演播导入建好后：选角进行中，合成暂停
            castingHoldAfter = 2
            await store.prepareNarrationChoice()
            store.chooseNarration(.multi)
            if let summary = await store.create() { await model.finishImport(summary, narration: .multi) }
            await model.beginCasting()
            for _ in 0..<100 where model.casting?.done == 0 { try? await Task.sleep(for: .milliseconds(100)) }
        case .importProgress:
            store.progress = (5, 12)
            store.phase = .creating
            store.step = 3
        default: break
        }
    }

    // MARK: - 制作页

    private static func openStudio(_ page: SmokePage, _ model: AppModel, launch: LaunchOptions) async {
        guard let (url, _) = await create("青崖录", text: SmokeBooks.volumes) else { return }
        if page == .storageError {
            // 缓存目录只读：模拟外置盘只读 / 断开，渲染器写第一句就暂停并显示横幅
            let audio = url.appendingPathComponent("cache/audio", isDirectory: true)
            try? FileManager.default.createDirectory(at: audio, withIntermediateDirectories: true)
            try? FileManager.default.setAttributes([.posixPermissions: 0o555], ofItemAtPath: audio.path)
        }
        await model.open(url: url)
        guard let store = model.project else { return }
        switch page {
        case .studioFlat:
            await store.setStructure(.flat)
        case .drawer:
            let target = store.segments.dropFirst(4).first
            store.selectedSegmentID = target?.id
            store.expandedSegmentID = target?.id
        case .queue:
            await model.renderer?.enqueueBook()
            model.showQueue = true
        case .settings:
            model.openSettings(launch.settingsTab.flatMap(SettingsTab.init(rawValue:)) ?? .general)
        case .play:
            // 等前 8 句合成好，从第 3 句开始播（假引擎出静音）
            await waitReady(store, count: 8)
            store.selectedSegmentID = store.segments.dropFirst(2).first?.id
            await model.togglePlayback()
        case .buffering:
            // 暂停渲染后从章首播：第一句还没合成，播放条显示“等待合成”
            model.renderer?.pause()
            await model.togglePlayback()
        case .skip:
            // 第 9 句会失败：从第 6 句开始播，播过它时播放条提示“第 9 句合成失败，已跳过 · 重试”
            await waitSettled(store, count: 14)
            store.selectedSegmentID = store.segments.dropFirst(5).first?.id
            await model.togglePlayback()
            for _ in 0..<200 where model.player?.skipNotice == nil { try? await Task.sleep(for: .milliseconds(100)) }
        case .pending:
            // 渲染器暂停后点第 21 句：位置定到它，显示“正在合成这一句…”
            await waitReady(store, count: 3)
            model.renderer?.pause()
            let target = store.segments.dropFirst(20).first?.id
            store.selectedSegmentID = target
            if let target { await model.play(from: target) }
        case .cache, .cacheDone:
            // 放一个 3 MB 的孤儿缓存文件，打开“存放位置”，统计后点“清理缓存…”
            await waitReady(store, count: 6)
            let orphan = store.url.appendingPathComponent("cache/audio/ef/\(String(repeating: "ef", count: 32)).wav")
            try? FileManager.default.createDirectory(at: orphan.deletingLastPathComponent(), withIntermediateDirectories: true)
            try? Data(count: 3 * 1_048_576).write(to: orphan)
            model.openSettings(.storage)
            await model.cacheCleanup.measure(store: store)
            model.cacheCleanup.askConfirm()
            if page == .cacheDone { await model.cacheCleanup.clean(store: store, renderer: model.renderer) }
        default:
            break
        }
    }

    /// 等前 count 句都有结果（就绪或失败）。
    static func waitSettled(_ store: ProjectStore, count: Int) async {
        for _ in 0..<300 where store.segments.prefix(count).contains(where: { $0.status != .ready && $0.status != .failed }) {
            try? await Task.sleep(for: .milliseconds(100))
        }
    }

    static func waitReady(_ store: ProjectStore, count: Int) async {
        for _ in 0..<300 where store.segments.prefix(count).contains(where: { $0.status != .ready }) {
            try? await Task.sleep(for: .milliseconds(100))
        }
    }

    /// 在临时项目目录里建一本书。
    static func create(_ title: String, text: String) async -> (URL, ProjectSummary)? {
        let source = directory.appendingPathComponent("\(title).txt")
        let dest = directory.appendingPathComponent("projects/\(title).awproj", isDirectory: true)
        do {
            try text.write(to: source, atomically: true, encoding: .utf8)
            try FileManager.default.createDirectory(at: dest.deletingLastPathComponent(), withIntermediateDirectories: true)
            if FileManager.default.fileExists(atPath: dest.path) { try FileManager.default.removeItem(at: dest) }
            let path = source.path
            let session = try await Task.detached { try ImportSession.open(path: path) }.value
            let structure: ProjectStructure = session.preview().hasVolumes ? .volumes : .flat
            let summary = try await session.createProject(
                dest: dest.path, options: ProjectCreateOptions(structure: structure, language: nil),
                listener: NoImportProgress(), cancel: CancelToken())
            return (dest, summary)
        } catch {
            NSLog("冒烟建书失败：%@", CoreErrorText.message(error))
            return nil
        }
    }
}

private final class NoImportProgress: ImportProgressListener, @unchecked Sendable {
    func onProgress(doneChapters: UInt32, totalChapters: UInt32, chars: UInt64) {}
}

/// 冒烟用的示例书文本（原创）。
enum SmokeBooks {
    private static let lines = [
        "雨是从傍晚开始下的，一直没有停。", "“你来了。”林舟没有抬头。", "“你怎么知道我会来？”苏晚把伞靠在门边。",
        "墙上的旧钟走得很慢，秒针每一下都像在犹豫。", "他没回答，只是侧过身让她进来。", "屋里只有一盏台灯，光圈刚好照亮桌上那封没拆的信。",
        "“外面雨很大，先进来吧。”", "她在门口站了一会儿，像在等什么。", "窗外的梧桐叶被雨打得沙沙响。",
        "“这封信，你还留着。”", "他把信推到她面前，什么也没说。", "灯花爆了一下，屋里又暗了些。",
    ]
    private static let chapterNames = ["惊蛰", "春分", "白露", "霜降"]
    private static let volumeNames = ["少年", "江湖", "归途"]

    static let volumes: String = {
        var out = "内容简介\n一个少年在山中长大，后来走进江湖的故事。\n"
        for (v, vname) in volumeNames.enumerated() {
            out += "第\(cn(v + 1))卷 \(vname)\n"
            for (c, cname) in chapterNames.enumerated() {
                out += "第\(cn(v * 4 + c + 1))章 \(cname)\n"
                let count = v == 0 && c == 0 ? 36 : 8
                for i in 0..<count {
                    out += (v == 0 && c == 0 && i == 7 ? "那封信上写着一行字，这一句会失败。" : lines[(i + c) % lines.count]) + "\n"
                }
            }
        }
        return out
    }()

    static let flat: String = (1...6).map { c in
        "第\(cn(c))章 \(["开端", "雨夜", "来客", "回声", "长街", "灯塔"][c - 1])\n" + lines.prefix(8).joined(separator: "\n")
    }.joined(separator: "\n") + "\n"

    static let english = """
    Chapter 1 The Raven
    Once upon a midnight dreary, while I pondered, weak and weary.
    Over many a quaint and curious volume of forgotten lore.
    While I nodded, nearly napping, suddenly there came a tapping.

    """

    private static func cn(_ n: Int) -> String {
        let d = ["", "一", "二", "三", "四", "五", "六", "七", "八", "九"]
        if n < 10 { return d[n] }
        return (n / 10 == 1 ? "十" : d[n / 10] + "十") + d[n % 10]
    }
}
