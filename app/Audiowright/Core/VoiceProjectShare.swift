// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Darwin
import Foundation

/// 由调用方在后台执行。只在数据库和所有明确选择的声音都验证完毕后发布分享目录。
enum VoiceProjectShare {
    enum Failure: LocalizedError {
        case path, exists, publish, privateSource

        var errorDescription: String? {
            switch self {
            case .path: "请选择项目包以外的本机新目录，路径不能含有链接。"
            case .exists: "分享目录已存在，请选择一个新名称。"
            case .publish: "无法写入分享目录，请检查磁盘和文件夹权限。"
            case .privateSource: "声音来源含有本机路径或接口地址，请取消勾选该声音。"
            }
        }
    }

    static func soundReferences(in project: Project) throws -> [SoundReference] {
        try project.chapters().flatMap { chapter in
            try project.mixClips(chapterId: chapter.id).map {
                SoundReference(fingerprint: $0.settings.fingerprint, kind: $0.settings.kind, frames: $0.settings.frames)
            }
        }
    }

    static func shareableSounds(in project: Project, source: URL) throws -> [SoundAsset] {
        let used = Set(try soundReferences(in: project))
        guard !used.isEmpty, FileManager.default.fileExists(atPath: source.appendingPathComponent("sounds").path)
        else { return [] }
        let directory = try SoundFiles.folder(source, create: false)
        return try SoundFiles.index(directory).filter { asset in
            asset.shareable && !SoundPreset.isBuiltin(asset.id) && !BuiltinSound.isBuiltin(asset.id)
                && used.contains(SoundReference(asset))
                && (try? SoundFiles.check(asset, root: source)) != nil
        }
    }

    static func export(project: Project, source: URL, destination: URL,
                       selectedVoiceIDs: Set<String>, selectedSoundIDs: Set<String> = [],
                       vault: VoiceVault = .shared, willPublish: () throws -> Void = {}) throws {
        let parent = destination.deletingLastPathComponent()
        let name = destination.lastPathComponent
        guard source.isFileURL, destination.isFileURL, !name.isEmpty, name != ".", name != "..",
              !name.contains("/"), !destination.path.contains("\0"), !source.path.contains("\0")
        else { throw Failure.path }
        try checkDirectory(parent)
        let directory = open(parent.path, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC)
        guard directory >= 0 else { throw Failure.path }
        defer { close(directory) }
        var attributes = stat()
        guard fstatat(directory, name, &attributes, AT_SYMLINK_NOFOLLOW) != 0, errno == ENOENT
        else { throw Failure.exists }

        let stagingName = ".awshare-\(UUID().uuidString)"
        guard mkdirat(directory, stagingName, 0o700) == 0 else { throw Failure.publish }
        let staging = parent.appendingPathComponent(stagingName, isDirectory: true)
        var published = false
        defer { if !published { try? FileManager.default.removeItem(at: staging) } }

        let copy = staging.appendingPathComponent("共享项目.awproj", isDirectory: true)
        try project.exportShareSnapshot(source: source.path, destination: copy.path)
        // 必须按刚生成的快照求交集，不能用勾选时的角色列表或变化中的源库。
        let references: [String]
        // 发布目录之前必须关闭快照连接，让 SQLite 在旧路径清理临时文件。
        do {
            let snapshot = try Project.open(path: copy.path)
            references = try snapshot.referencedVoiceIds()
            // 没有勾选也要调用：本书用到的内置素材总是随副本带上。
            try SoundShare.copy(from: source, to: copy, selected: selectedSoundIDs,
                                references: soundReferences(in: snapshot))
        }
        let selected = selectedVoiceIDs.intersection(references).filter { $0.hasPrefix("clone:") }.sorted()
        for (index, id) in selected.enumerated() {
            try Task.checkCancellation()
            let url = staging.appendingPathComponent("声音-\(index + 1).awvoice")
            try vault.exportVoice(id, to: url)
            let record = try vault.inspect(url)
            guard record.id == id else { throw VoiceVaultError.conflict }
            // 正常来源是文件名、现场录音或 VoiceDesign。不可改写已绑定的来源和同意记录。
            guard !record.source.contains("/"), !record.source.contains("\\") else { throw Failure.privateSource }
        }
        // 只有测试会传：在素材备齐、发布之前插入一次撤销。
        try willPublish()
        // 导出其他声音期间可能发生撤销；发布前再从库中核对每一项。
        for id in selected { try vault.checkUsable(id) }
        try Task.checkCancellation()
        guard renameatx_np(directory, stagingName, directory, name, UInt32(RENAME_EXCL)) == 0 else {
            throw errno == EEXIST ? Failure.exists : Failure.publish
        }
        published = true
    }

    private static func checkDirectory(_ directory: URL) throws {
        var path = directory.path
        while path != "/" {
            guard path.hasPrefix("/"), !path.isEmpty else { throw Failure.path }
            // macOS 的系统临时路径通过 /var 和 /tmp 进入 /private。
            if path == "/var" || path == "/tmp" { break }
            var info = stat()
            guard lstat(path, &info) == 0, info.st_mode & S_IFMT == S_IFDIR else { throw Failure.path }
            path = (path as NSString).deletingLastPathComponent
        }
    }
}
