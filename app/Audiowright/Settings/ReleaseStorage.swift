// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

/// 模型目录的查找、空间和残留。只用 Foundation，可脱离主程序单独测试。
enum ReleaseStorage {
    static let partialPrefix = ".aw-partial-"
    /// Hugging Face 工具没下完的文件。只要还在，推理端就认为整个模型没下完。
    static let incompleteSuffix = ".incomplete"
    /// 比这更近写过的 .incomplete 可能正在下载，不清理。
    static let activeWindow: TimeInterval = 120

    struct Volume: Sendable, Equatable {
        let name: String
        let available: Int64?
        let isStartup: Bool
    }

    /// 未完成下载留下的暂存目录，或 Hugging Face 工具没下完的文件。
    struct Residue: Sendable, Equatable {
        let url: URL
        let bytes: Int64
        var blocksModel: Bool { url.lastPathComponent.hasSuffix(incompleteSuffix) }
    }

    static func folder(_ repository: String) -> String {
        "models--" + repository.replacingOccurrences(of: "/", with: "--")
    }

    /// 根目录可以是放着 hub 的上一级，也可以是 hub 本身，和 ModelCatalog 的查找顺序一致。
    static func bases(_ root: URL) -> [URL] {
        [root, root.appendingPathComponent("hub", isDirectory: true)]
    }

    /// 新模型放哪：已有 hub 且根下没有模型时放进 hub，避免同一目录出现两套布局。
    static func installBase(_ root: URL) -> URL {
        let hub = bases(root)[1]
        var isDirectory: ObjCBool = false
        guard FileManager.default.fileExists(atPath: hub.path, isDirectory: &isDirectory), isDirectory.boolValue,
              repositories(root).isEmpty else { return root }
        return hub
    }

    /// 指定修订已有的快照目录。文件齐不齐、推理端认不认，由调用方另行判断。
    static func snapshot(root: URL, repository: String, revision: String) -> URL? {
        bases(root).map {
            $0.appendingPathComponent("\(folder(repository))/snapshots/\(revision)", isDirectory: true)
        }.first { FileManager.default.fileExists(atPath: $0.path) }
    }

    /// 所在的外置盘没有接上。这时目录不存在，但不能当成空的，也不能重新建一个。
    static func isDisconnected(_ url: URL) -> Bool {
        let parts = url.standardizedFileURL.pathComponents
        guard parts.count > 2, parts[1] == "Volumes" else { return false }
        return !FileManager.default.fileExists(atPath: "/Volumes/" + parts[2])
    }

    /// 目录还没建时，看它最近的已存在上级所在的卷。
    static func volume(at url: URL) -> Volume {
        var probe = url.standardizedFileURL
        while !FileManager.default.fileExists(atPath: probe.path), probe.path != "/" { probe.deleteLastPathComponent() }
        let keys: Set<URLResourceKey> = [.volumeNameKey, .volumeIdentifierKey, .volumeAvailableCapacityKey,
                                         .volumeAvailableCapacityForImportantUsageKey]
        let values = try? probe.resourceValues(forKeys: keys)
        func identifier(_ path: String) -> NSObject? {
            (try? URL(fileURLWithPath: path).resourceValues(forKeys: [.volumeIdentifierKey]))?.volumeIdentifier as? NSObject
        }
        let current = values?.volumeIdentifier as? NSObject
        let startup = current.map { [identifier("/"), identifier(NSHomeDirectory())].contains($0) } ?? false
        // exFAT 等卷的“重要用途”容量恒为 0，取两者较大值。
        let sizes = [values?.volumeAvailableCapacityForImportantUsage, values?.volumeAvailableCapacity.map(Int64.init)]
        return Volume(name: values?.volumeName ?? "未知磁盘", available: sizes.compactMap { $0 }.max(), isStartup: startup)
    }

    /// 本 App 的暂存目录全部列出；缓存里没下完的文件只列 repository 的，其他模型的与本 App 无关。
    static func residues(root: URL, repository: String? = nil) -> [Residue] {
        partials(root) + (repository.map { incomplete(root: root, repository: $0) } ?? [])
    }

    private static func incomplete(root: URL, repository: String) -> [Residue] {
        bases(root).flatMap { base in
            let blobs = base.appendingPathComponent(folder(repository)).appendingPathComponent("blobs")
            return ((try? FileManager.default.contentsOfDirectory(at: blobs, includingPropertiesForKeys: nil)) ?? [])
                .filter { $0.lastPathComponent.hasSuffix(incompleteSuffix) }
                .map { Residue(url: $0, bytes: Int64((try? $0.resourceValues(forKeys: [.fileSizeKey]))?.fileSize ?? 0)) }
        }.sorted { $0.url.path < $1.url.path }
    }

    private static func partials(_ root: URL) -> [Residue] {
        bases(root).flatMap { base in
            repositories(base).flatMap { repo in
                ((try? FileManager.default.contentsOfDirectory(at: repo, includingPropertiesForKeys: nil)) ?? [])
                    .filter { $0.lastPathComponent.hasPrefix(partialPrefix) }
                    .map { Residue(url: $0, bytes: size($0)) }
            }
        }.sorted { $0.url.path < $1.url.path }
    }

    /// 删除残留，返回释放的字节数。正在下载的仓库持有锁、刚写过的文件可能还在下载，都跳过。
    static func clean(_ residues: [Residue]) throws -> Int64 {
        var freed: Int64 = 0
        for item in residues where item.blocksModel && item.url.deletingLastPathComponent().lastPathComponent == "blobs" {
            let written = try FileManager.default.attributesOfItem(atPath: item.url.path)[.modificationDate] as? Date
            guard let written, Date().timeIntervalSince(written) > activeWindow else { continue }
            try FileManager.default.removeItem(at: item.url)
            freed += item.bytes
        }
        for item in residues where item.url.lastPathComponent.hasPrefix(partialPrefix) {
            let lock = open(item.url.deletingLastPathComponent().path, O_RDONLY)
            guard lock >= 0 else { continue }
            defer { close(lock) }
            guard flock(lock, LOCK_EX | LOCK_NB) == 0 else { continue }
            try FileManager.default.removeItem(at: item.url)
            freed += item.bytes
        }
        return freed
    }

    static func size(_ directory: URL) -> Int64 {
        let keys: Set<URLResourceKey> = [.fileSizeKey, .isRegularFileKey]
        guard let walker = FileManager.default.enumerator(at: directory, includingPropertiesForKeys: Array(keys))
        else { return 0 }
        return walker.reduce(into: Int64(0)) { total, item in
            guard let values = try? (item as? URL)?.resourceValues(forKeys: keys), values.isRegularFile == true else { return }
            total += Int64(values.fileSize ?? 0)
        }
    }

    /// 写满时系统给的错误可能是 Cocoa 或 POSIX，统一判断。
    static func isDiskFull(_ error: any Error) -> Bool {
        let value = error as NSError
        if value.domain == NSCocoaErrorDomain && value.code == NSFileWriteOutOfSpaceError { return true }
        if value.domain == NSPOSIXErrorDomain && [ENOSPC, EDQUOT].contains(Int32(value.code)) { return true }
        return (value.userInfo[NSUnderlyingErrorKey] as? any Error).map(isDiskFull) ?? false
    }

    private static func repositories(_ base: URL) -> [URL] {
        ((try? FileManager.default.contentsOfDirectory(at: base, includingPropertiesForKeys: nil)) ?? [])
            .filter { $0.lastPathComponent.hasPrefix("models--") }
    }
}
