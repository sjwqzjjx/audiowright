// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import CryptoKit
import Darwin
import Foundation

struct SoundGeneration: Codable, Equatable, Sendable {
    var prompt: String
    var modelVersion: String
    var parameters: [String: String]
    var seed: UInt64?
}

struct SoundAsset: Identifiable, Codable, Equatable, Sendable {
    let id: String
    var name: String
    let kind: String
    let frames: Int64
    let fingerprint: String
    var tags: [String]
    let originalRate: Double
    let originalChannels: Int
    var source: String
    var originalHash: String?
    var license: String
    /// 作者或来源链接，由用户填写，随分享副本保留（署名许可需要）。
    var credit: String?
    var shareable: Bool
    var generation: SoundGeneration?
    // 每次打开从文件核对，不信任清单里上次的状态。
    var problem: String?
    /// 只丢了原件时混音不受影响，仍可使用。
    var originalProblem: String?
    var isUsable: Bool { problem == nil }
    var duration: Double { Double(frames) / 48_000 }
    var typeName: String { Self.kinds[kind] ?? "未知" }
    static let kinds = ["ambience": "环境声", "music": "配乐", "sfx": "音效"]

    func matches(_ query: String) -> Bool {
        let search = ([name, typeName] + tags).joined(separator: " ")
        return query.split(whereSeparator: \.isWhitespace).allSatisfy { search.localizedCaseInsensitiveContains($0) }
    }

    func rawURL(in project: URL) -> URL {
        project.appendingPathComponent("sounds/\(fingerprint).f32")
    }

    func validate() throws {
        guard !id.isEmpty, !name.isEmpty, name.utf8.count <= 512, Self.kinds[kind] != nil,
              frames > 0, frames <= 48_000 * 60 * 60 * 12,
              originalRate > 0, originalRate < Double(Int.max), (1...2).contains(originalChannels), !license.isEmpty,
              SoundFiles.isHash(fingerprint), originalHash.map(SoundFiles.isHash) ?? true else {
            throw SoundError.invalid
        }
    }
}

enum SoundError: LocalizedError {
    case invalid, mismatch, permission, localPath, format, consent, stale, playback, builtin, offline
    case duplicate(String), damaged(String)

    var errorDescription: String? {
        switch self {
        case .invalid: "素材清单或文件不完整，请检查项目。"
        case .mismatch: "文件长度或指纹不匹配，未替换原素材。"
        case .permission: "请填写名称和许可，并确认你有权分发。"
        case .localPath: "名称、标签、许可和来源会随项目分享，不能包含本机文件路径。网址可以保留。"
        case .offline: "素材所在的磁盘没有连接，接上后再试。"
        case .builtin: "内置素材不能修改或删除。"
        case .duplicate(let name): "素材库里已有相同的音频「\(name)」，可以直接使用或编辑它。"
        case .damaged(let name): "素材「\(name)」的文件已损坏或缺失。请取消勾选它，或先在声音库里修复，再重新分享。"
        case .format: "无法读取音频，请选择有效的单声道或双声道音频文件。"
        case .consent: "请单独确认本次音效分析范围。"
        case .stale: "项目或原句已经变化，请刷新并重新确认。"
        case .playback: "无法播放此素材，请检查音频设备。"
        }
    }
}

enum SoundFiles {
    static func isHash(_ value: String) -> Bool {
        value.utf8.count == 64 && value.utf8.allSatisfy { (48...57).contains($0) || (97...102).contains($0) }
    }

    // file://、/目录/…、~/…、C:\…。网址和“和/或”这类斜杠不算。
    private static let localPath = SoundPattern([
        #"(?i)file:/|\\\\"#,
        // 系统目录：前面是字母、数字或网址字符时是网址的一部分，其余（中文、标点、行首）都算本机路径。
        #"(?<![a-z0-9_%.~/-])/(?:users|volumes|home|private|tmp|var|library|applications|system|opt|mnt|media|root|network)/"#,
        #"(?:^|[\s"'“‘(（\[：:=,，；;])/[^\s/]+/"#,
        #"(?<![a-z0-9/])~[a-z0-9_.-]*/"#,
        #"(?<![a-z0-9])[a-z]:(?:\\|/(?!/))"#
    ].joined(separator: "|"))

    /// 只约束会随项目带走的说明文字。真正用作路径的只有指纹，另由 `isHash` 把关。
    static func isPublic(_ values: [String?]) -> Bool {
        values.compactMap { $0 }.allSatisfy { !localPath.matches($0) && !$0.contains("\0") }
    }

    static func folder(_ root: URL, create: Bool = true) throws -> URL {
        guard root.isFileURL else { throw SoundError.invalid }
        guard !ReleaseStorage.isDisconnected(root) else { throw SoundError.offline }
        let path = root.appendingPathComponent("sounds", isDirectory: true)
        if create && mkdir(path.path, 0o700) != 0 && errno != EEXIST { throw SoundError.invalid }
        var info = stat()
        guard lstat(path.path, &info) == 0, info.st_mode & S_IFMT == S_IFDIR else { throw SoundError.invalid }
        return path
    }

    static func input(_ url: URL) throws -> FileHandle {
        let fd = open(url.path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK)
        guard fd >= 0 else { throw SoundError.invalid }
        var info = stat()
        guard fstat(fd, &info) == 0, info.st_mode & S_IFMT == S_IFREG, info.st_nlink == 1 else {
            close(fd)
            throw SoundError.invalid
        }
        return FileHandle(fileDescriptor: fd, closeOnDealloc: true)
    }

    static func read<T: Decodable>(_ url: URL, fallback: T) throws -> T {
        var info = stat()
        if lstat(url.path, &info) != 0 && errno == ENOENT { return fallback }
        let handle = try input(url)
        defer { try? handle.close() }
        guard let data = try handle.readToEnd() else { throw SoundError.invalid }
        return try JSONDecoder().decode(T.self, from: data)
    }

    static func index(_ directory: URL) throws -> [SoundAsset] {
        let assets: [SoundAsset] = try read(directory.appendingPathComponent("index.json"), fallback: [])
        guard Set(assets.map(\.id)).count == assets.count else { throw SoundError.invalid }
        for asset in assets { try asset.validate() }
        return assets
    }

    static func save(_ assets: [SoundAsset], in directory: URL) throws {
        try JSONEncoder().encode(assets).write(to: directory.appendingPathComponent("index.json"), options: .atomic)
    }

    static func hex(_ digest: SHA256.Digest) -> String {
        digest.map { String(format: "%02x", $0) }.joined()
    }

    // 一边复制一边校验，指纹与写出的字节始终来自同一文件句柄。
    @discardableResult
    static func digest(_ url: URL, bytes: Int64? = nil, writing output: FileHandle? = nil) throws -> String {
        let handle = try input(url)
        defer { try? handle.close() }
        var hash = SHA256()
        var size: Int64 = 0
        while let data = try handle.read(upToCount: 256 * 1024), !data.isEmpty {
            try Task.checkCancellation()
            size += Int64(data.count)
            if let bytes, size > bytes { throw SoundError.mismatch }
            hash.update(data: data)
            try output?.write(contentsOf: data)
        }
        if let bytes, size != bytes { throw SoundError.mismatch }
        return hex(hash.finalize())
    }

    /// 只核对混音音频。原件只用于修复，缺了不影响使用。
    static func check(_ asset: SoundAsset, root: URL) throws {
        try asset.validate()
        _ = try folder(root, create: false)
        guard try digest(asset.rawURL(in: root), bytes: asset.frames * 8) == asset.fingerprint else {
            throw SoundError.mismatch
        }
    }

    static func output(_ url: URL) throws -> FileHandle {
        let fd = open(url.path, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC | O_NOFOLLOW, 0o600)
        guard fd >= 0 else { throw SoundError.invalid }
        return FileHandle(fileDescriptor: fd, closeOnDealloc: true)
    }
}
