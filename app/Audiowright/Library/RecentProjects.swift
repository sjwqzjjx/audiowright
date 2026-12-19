// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation
import Observation
import os

private let log = Logger(subsystem: "org.audiowright.app", category: "RecentProjects")

/// 书架上的一本书：项目位置（路径 + bookmark）和书架要显示的摘要。
struct RecentProject: Codable, Identifiable, Equatable, Sendable {
    let id: UUID
    var path: String
    /// 文件书签：项目被移动或改名后仍能找到；外置盘没挂载时解析失败。
    var bookmark: Data?
    var title: String
    var author: String?
    var language: String
    var chapterCount: Int
    var volumeCount: Int
    var charCount: UInt64
    var lastOpened: Date
    var lastChapterTitle: String?
    var progress: Double
}

/// 最近项目列表，存 Application Support/Audiowright/recent-projects.json。
/// App 不在沙盒里，用普通书签（不带 security scope）。
@Observable
@MainActor
final class RecentProjectsStore {
    private(set) var items: [RecentProject] = []
    @ObservationIgnored private let fileURL: URL

    init(fileURL: URL) {
        self.fileURL = fileURL
        items = Self.load(fileURL)
    }

    static var defaultFileURL: URL {
        let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent("Library/Application Support")
        return support.appendingPathComponent("Audiowright/recent-projects.json")
    }

    /// 打开或新建项目后记一笔：同一路径只留一项，更新摘要和时间。
    func record(summary: ProjectSummary, at url: URL, now: Date = .now) {
        let path = url.standardizedFileURL.path
        let old = items.first { $0.path == path }
        let entry = RecentProject(
            id: old?.id ?? UUID(), path: path, bookmark: Self.bookmark(for: url) ?? old?.bookmark,
            title: summary.title, author: summary.author, language: summary.language,
            chapterCount: Int(summary.chapterCount), volumeCount: Int(summary.volumeCount),
            charCount: summary.charCount, lastOpened: now,
            lastChapterTitle: old?.lastChapterTitle, progress: old?.progress ?? 0)
        items = Self.sorted(items.filter { $0.path != path } + [entry])
        save()
    }

    func update(id: UUID, progress: Double, lastChapterTitle: String?) {
        items = items.map { item in
            guard item.id == id else { return item }
            var next = item
            next.progress = progress
            next.lastChapterTitle = lastChapterTitle
            return next
        }
        save()
    }

    func remove(id: UUID) {
        items = items.filter { $0.id != id }
        save()
    }

    /// 项目现在在哪：先解书签（跟随移动 / 改名），失败再看原路径；都不在返回 nil。
    func resolve(_ item: RecentProject) -> URL? {
        if let data = item.bookmark {
            var stale = false
            if let url = try? URL(resolvingBookmarkData: data, options: [.withoutUI, .withoutMounting],
                                  relativeTo: nil, bookmarkDataIsStale: &stale),
               FileManager.default.fileExists(atPath: url.path) {
                if url.standardizedFileURL.path != item.path || stale { refresh(item, to: url) }
                return url
            }
        }
        let url = URL(fileURLWithPath: item.path, isDirectory: true)
        return FileManager.default.fileExists(atPath: url.path) ? url : nil
    }

    func isMissing(_ item: RecentProject) -> Bool { resolve(item) == nil }

    // MARK: - 存取

    private func refresh(_ item: RecentProject, to url: URL) {
        let path = url.standardizedFileURL.path
        let bookmark = Self.bookmark(for: url) ?? item.bookmark
        // 在视图求值期间解析时不能同步改被观察的数组，推迟到下一轮
        Task { @MainActor [weak self] in
            guard let self else { return }
            self.items = self.items.map { old in
                guard old.id == item.id else { return old }
                var next = old
                next.path = path
                next.bookmark = bookmark
                return next
            }
            self.save()
        }
    }

    private static func bookmark(for url: URL) -> Data? {
        do {
            return try url.bookmarkData(options: [], includingResourceValuesForKeys: nil, relativeTo: nil)
        } catch {
            log.notice("无法为 \(url.path, privacy: .public) 建书签：\(error.localizedDescription, privacy: .public)")
            return nil
        }
    }

    private static func sorted(_ items: [RecentProject]) -> [RecentProject] {
        items.sorted { $0.lastOpened > $1.lastOpened }
    }

    private static func load(_ url: URL) -> [RecentProject] {
        guard let data = try? Data(contentsOf: url) else { return [] }
        do {
            return sorted(try JSONDecoder().decode([RecentProject].self, from: data))
        } catch {
            log.error("最近项目文件无法解析，忽略：\(error.localizedDescription, privacy: .public)")
            return []
        }
    }

    private func save() {
        do {
            try FileManager.default.createDirectory(at: fileURL.deletingLastPathComponent(),
                                                    withIntermediateDirectories: true)
            try JSONEncoder().encode(items).write(to: fileURL, options: .atomic)
        } catch {
            log.error("写最近项目失败：\(error.localizedDescription, privacy: .public)")
        }
    }
}
