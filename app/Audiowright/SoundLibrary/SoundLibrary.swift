// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

actor SoundLibrary {
    static let shared = SoundLibrary()
    static let changed = Notification.Name("Audiowright.SoundLibrary.changed")

    /// 核对过的文件：路径 → 大小、修改时间、inode 和摘要。文件没动就不重算，几小时的环境声也能立刻列出。
    private struct Stamp: Equatable {
        let size: Int64, seconds: Int, nanoseconds: Int, inode: UInt64
    }
    private var verifiedFiles: [String: (stamp: Stamp, hash: String)] = [:]

    private func stamp(_ url: URL) throws -> Stamp {
        var info = stat()
        guard lstat(url.path, &info) == 0, info.st_mode & S_IFMT == S_IFREG else { throw SoundError.invalid }
        return Stamp(size: info.st_size, seconds: info.st_mtimespec.tv_sec,
                     nanoseconds: info.st_mtimespec.tv_nsec, inode: info.st_ino)
    }

    private func digest(_ url: URL) throws -> String {
        let before = try stamp(url)
        if let known = verifiedFiles[url.path], known.stamp == before { return known.hash }
        let hash = try SoundFiles.digest(url)
        verifiedFiles[url.path] = try stamp(url) == before ? (before, hash) : nil
        return hash
    }

    func hasFile(_ asset: SoundAsset, root: URL) -> Bool {
        (try? stamp(asset.rawURL(in: root)).size) == asset.frames * 8
    }

    private func check(_ asset: SoundAsset, root: URL) throws {
        try asset.validate()
        _ = try SoundFiles.folder(root, create: false)
        guard hasFile(asset, root: root), try digest(asset.rawURL(in: root)) == asset.fingerprint else {
            throw SoundError.mismatch
        }
    }

    /// 所有书共用的素材库，位置可以在“设置 → 存放位置”里改。
    static var sharedRoot: URL { AppSettings.savedSoundLibrary() }

    /// 将素材复制给书籍，后续删除或编辑公共素材不影响已有音轨。
    func copyAsset(_ asset: SoundAsset, from source: URL, to target: URL) throws -> SoundAsset {
        let current = try verified(asset, projectURL: source)
        if let same = try load(projectURL: target).first(where: { SoundReference($0) == SoundReference(current) }) {
            return try verified(same, projectURL: target)
        }
        let directory = try SoundFiles.folder(target)
        var assets = try SoundFiles.index(directory)
        guard !assets.contains(where: { $0.id == current.id }) else { throw SoundError.stale }
        func copy(_ file: URL, to destination: URL, hash: String) throws {
            let temp = directory.appendingPathComponent(UUID().uuidString)
            defer { try? FileManager.default.removeItem(at: temp) }
            try FileManager.default.copyItem(at: file, to: temp)
            guard try SoundFiles.digest(temp) == hash else { throw SoundError.mismatch }
            try publish(temp, at: destination, hash: hash)
        }
        try copy(current.rawURL(in: source), to: current.rawURL(in: target), hash: current.fingerprint)
        if let hash = current.originalHash, current.originalProblem == nil {
            let original = hash + ".original"
            try copy(SoundFiles.folder(source).appendingPathComponent(original),
                     to: directory.appendingPathComponent(original), hash: hash)
        }
        try check(current, root: target)
        assets.append(current)
        try SoundFiles.save(assets, in: directory)
        NotificationCenter.default.post(name: Self.changed, object: target)
        return current
    }

    func load(projectURL: URL) throws -> [SoundAsset] {
        if projectURL == Self.sharedRoot {
            guard !ReleaseStorage.isDisconnected(projectURL) else { throw SoundError.offline }
            try FileManager.default.createDirectory(at: projectURL, withIntermediateDirectories: true)
        }
        let directory = try SoundFiles.folder(projectURL)
        var assets = try SoundFiles.index(directory)
        let count = assets.count
        for preset in SoundPreset.allCases where !assets.contains(where: { $0.id == preset.id }) {
            assets.append(try preset.create(in: directory))
        }
        if count != assets.count { try SoundFiles.save(assets, in: directory) }
        return try checked(assets, root: projectURL)
    }

    func refresh(projectURL: URL) throws -> [SoundAsset] {
        try load(projectURL: projectURL)
    }

    private func checked(_ assets: [SoundAsset], root: URL) throws -> [SoundAsset] {
        let isShared = root == Self.sharedRoot
        return try assets.map { asset in
            var result = asset
            // 公共库里的内置素材可能有上千个，列表里只看文件大小，使用前再核对指纹。
            if isShared, BuiltinSound.isBuiltin(asset.id), hasFile(asset, root: root) {
                result.problem = nil
                return result
            }
            do {
                try check(asset, root: root)
                result.problem = nil
            } catch is CancellationError {
                throw CancellationError()
            } catch {
                result.problem = "混音音频缺失或指纹不符"
            }
            result.originalProblem = nil
            if let hash = asset.originalHash,
               (try? digest(root.appendingPathComponent("sounds/\(hash).original"))) != hash {
                result.originalProblem = "导入时的原件缺失或损坏，不影响混音和导出"
            }
            return result
        }
    }

    func verified(_ asset: SoundAsset, projectURL: URL) throws -> SoundAsset {
        let index = try SoundFiles.index(SoundFiles.folder(projectURL, create: false))
        guard let current = index.first(where: { $0.id == asset.id && $0.fingerprint == asset.fingerprint }) else {
            throw SoundError.stale
        }
        try check(current, root: projectURL)
        return current
    }

    /// 改说明信息。音频、类别和指纹不变，已有音轨不受影响。
    func update(_ asset: SoundAsset, projectURL: URL, name: String, tags: [String], license: String,
                credit: String, shareable: Bool) throws -> SoundAsset {
        guard !SoundPreset.isBuiltin(asset.id), !BuiltinSound.isBuiltin(asset.id) else { throw SoundError.builtin }
        let directory = try SoundFiles.folder(projectURL, create: false)
        let assets = try SoundFiles.index(directory)
        guard let old = assets.first(where: { $0.id == asset.id && $0.fingerprint == asset.fingerprint }) else {
            throw SoundError.stale
        }
        var next = old
        next.name = name.trimmingCharacters(in: .whitespacesAndNewlines)
        next.tags = tags
        next.license = license.trimmingCharacters(in: .whitespacesAndNewlines)
        next.credit = Self.optional(credit)
        next.shareable = shareable
        guard !next.name.isEmpty, !next.license.isEmpty else { throw SoundError.permission }
        guard SoundFiles.isPublic([next.name, next.license, next.credit] + tags) else { throw SoundError.localPath }
        try next.validate()
        try SoundFiles.save(assets.map { $0.id == next.id ? next : $0 }, in: directory)
        NotificationCenter.default.post(name: Self.changed, object: projectURL)
        return next
    }

    /// 从素材库移除，并清掉没有别的素材共用的文件。引用它的音轨会变成缺素材，由界面先说明。
    func remove(_ asset: SoundAsset, projectURL: URL) throws {
        guard !SoundPreset.isBuiltin(asset.id) else { throw SoundError.builtin }
        let directory = try SoundFiles.folder(projectURL, create: false)
        let assets = try SoundFiles.index(directory)
        guard let old = assets.first(where: { $0.id == asset.id && $0.fingerprint == asset.fingerprint }) else {
            throw SoundError.stale
        }
        let rest = assets.filter { $0.id != old.id }
        try SoundFiles.save(rest, in: directory)
        // 清单已不再引用，删除失败只是多占空间。
        if !rest.contains(where: { $0.fingerprint == old.fingerprint }) {
            try? FileManager.default.removeItem(at: old.rawURL(in: projectURL))
        }
        if let hash = old.originalHash, !rest.contains(where: { $0.originalHash == hash }) {
            try? FileManager.default.removeItem(at: directory.appendingPathComponent(hash + ".original"))
        }
        NotificationCenter.default.post(name: Self.changed, object: projectURL)
    }

    /// 打开工程时补齐混音用到、但文件不在或已损坏的内置素材（例如旧版分享的副本）。返回补了几个。
    @discardableResult
    func restoreBuiltins(projectURL: URL, references: Set<SoundReference>) throws -> Int {
        let missing = references.filter {
            (try? digest(projectURL.appendingPathComponent("sounds/\($0.fingerprint).f32"))) != $0.fingerprint
        }
        guard !missing.isEmpty else { return 0 }
        let directory = try SoundFiles.folder(projectURL)
        var assets = try SoundFiles.index(directory), restored = 0
        for preset in SoundPreset.allCases {
            let frames = preset.frames
            guard let wanted = missing.first(where: { $0.kind == preset.kind && $0.frames == frames }) else { continue }
            guard let asset = try? preset.create(in: directory, expected: wanted.fingerprint) else { continue }
            if !assets.contains(where: { $0.id == asset.id }) { assets.append(asset) }
            restored += 1
        }
        if restored > 0 {
            try SoundFiles.save(assets, in: directory)
            NotificationCenter.default.post(name: Self.changed, object: projectURL)
        }
        return restored
    }

    private static func optional(_ text: String) -> String? {
        let value = text.trimmingCharacters(in: .whitespacesAndNewlines)
        return value.isEmpty ? nil : value
    }

    func importFile(projectURL: URL, fileURL: URL, name: String, kind: String, tags: [String],
                    license: String, credit: String = "", shareable: Bool,
                    matching: SoundReference? = nil) throws -> SoundAsset {
        try store(projectURL, file: fileURL, name: name, kind: kind, tags: tags,
                  license: license, credit: credit, shareable: shareable, generation: nil, matching: matching)
    }

    func archive(_ file: URL, root: URL, music: Bool, version: String, params: String,
                 fallback: String = "") throws -> SoundAsset {
        defer { try? FileManager.default.removeItem(at: file) }
        let options = try JSONSerialization.jsonObject(with: Data(params.utf8)) as? [String: Any]
        let prompt = options?["prompt"] as? String ?? fallback
        let name = prompt.isEmpty ? (music ? "新配乐" : "新音效") : String(prompt.prefix(50))
        return try addGenerated(projectURL: root, fileURL: file, name: name, kind: music ? "music" : "sfx",
                                prompt: prompt, modelVersion: version, parameters: ["json": params],
                                seed: (options?["seed"] as? NSNumber)?.uint64Value,
                                license: "本机生成，分享前请核对模型许可")
    }

    func addGenerated(projectURL: URL, fileURL: URL, name: String, kind: String, prompt: String,
                      modelVersion: String, parameters: [String: String], seed: UInt64?,
                      license: String, shareable: Bool = false) throws -> SoundAsset {
        let generation = SoundGeneration(prompt: prompt, modelVersion: modelVersion, parameters: parameters, seed: seed)
        return try store(projectURL, file: fileURL, name: name, kind: kind, tags: [name],
                         license: license, shareable: shareable, generation: generation)
    }

    func relink(_ asset: SoundAsset, projectURL: URL, fileURL: URL) throws -> SoundAsset {
        let dir = try SoundFiles.folder(projectURL, create: false)
        guard let current = try SoundFiles.index(dir).first(where: { $0.id == asset.id }),
              current.fingerprint == asset.fingerprint else { throw SoundError.stale }
        return try store(projectURL, file: fileURL, name: current.name, kind: current.kind, tags: current.tags,
                         license: current.license, shareable: current.shareable,
                         generation: current.generation, replacing: current)
    }

    func restore(_ asset: SoundAsset, projectURL: URL) throws -> SoundAsset {
        let directory = try SoundFiles.folder(projectURL, create: false)
        guard let current = try SoundFiles.index(directory).first(where: { $0.id == asset.id }),
              current.fingerprint == asset.fingerprint else { throw SoundError.stale }
        if let preset = SoundPreset.allCases.first(where: { $0.id == current.id }) {
            let restored = try preset.create(in: directory, expected: current.fingerprint)
            guard restored.frames == current.frames else { throw SoundError.mismatch }
            NotificationCenter.default.post(name: Self.changed, object: projectURL)
            return current
        }
        guard let hash = current.originalHash else { throw SoundError.invalid }
        let original = directory.appendingPathComponent(hash + ".original")
        guard try SoundFiles.digest(original) == hash else { throw SoundError.mismatch }
        return try relink(current, projectURL: projectURL, fileURL: original)
    }

    private func store(_ root: URL, file: URL, name: String, kind: String, tags: [String], license: String,
                       credit: String = "", shareable: Bool, generation: SoundGeneration?, replacing: SoundAsset? = nil,
                       matching: SoundReference? = nil) throws -> SoundAsset {
        let name = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let license = license.trimmingCharacters(in: .whitespacesAndNewlines)
        guard file.isFileURL, !name.isEmpty, SoundAsset.kinds[kind] != nil, !license.isEmpty else {
            throw SoundError.permission
        }
        let credit = Self.optional(credit)
        guard SoundFiles.isPublic([name, license, credit] + tags) else { throw SoundError.localPath }
        let scoped = file.startAccessingSecurityScopedResource()
        defer { if scoped { file.stopAccessingSecurityScopedResource() } }
        let directory = try SoundFiles.folder(root)
        let token = UUID().uuidString
        let original = directory.appendingPathComponent(token + "." + file.pathExtension)
        let raw = directory.appendingPathComponent(token + ".pcm-part")
        let fm = FileManager.default
        defer {
            try? fm.removeItem(at: original)
            try? fm.removeItem(at: raw)
        }
        let values = try file.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey])
        guard values.isRegularFile == true, values.isSymbolicLink != true else { throw SoundError.format }
        try fm.copyItem(at: file, to: original)
        let originalHash = try SoundFiles.digest(original)
        let isRaw = file.pathExtension.lowercased() == "f32"
        let format: SoundAudio.Format
        if isRaw {
            let size = try original.resourceValues(forKeys: [.fileSizeKey]).fileSize ?? 0
            guard size > 0, size % 8 == 0 else { throw SoundError.format }
            let input = try SoundFiles.input(original)
            defer { try? input.close() }
            while let block = try input.read(upToCount: 262144), !block.isEmpty {
                try Task.checkCancellation()
                let finite = block.withUnsafeBytes { bytes in
                    bytes.count.isMultiple(of: 4) && stride(from: 0, to: bytes.count, by: 4).allSatisfy {
                        bytes.loadUnaligned(fromByteOffset: $0, as: Float.self).isFinite
                    }
                }
                guard finite else {
                    throw SoundError.format
                }
            }
            format = SoundAudio.Format(rate: 48000, channels: 2, frames: Int64(size / 8))
            try fm.copyItem(at: original, to: raw)
        } else {
            format = try SoundAudio.convert(original, to: raw)
        }
        let hash = try SoundFiles.digest(raw, bytes: format.frames * 8)
        let asset = replacing ?? SoundAsset(
            id: token, name: name, kind: kind, frames: format.frames, fingerprint: hash, tags: tags,
            originalRate: format.rate, originalChannels: format.channels,
            source: generation == nil ? file.lastPathComponent : "本机生成",
            originalHash: isRaw ? nil : originalHash, license: license, credit: credit, shareable: shareable, generation: generation)
        try asset.validate()
        if let matching, matching != SoundReference(asset) { throw SoundError.mismatch }
        guard hash == asset.fingerprint, format.frames == asset.frames else { throw SoundError.mismatch }
        if replacing == nil, let same = try SoundFiles.index(directory).first(where: { SoundReference($0) == SoundReference(asset) }) {
            // 同一段生成音直接沿用已有的一条，导入则告诉用户已经有了。
            if generation != nil, (try? check(same, root: root)) != nil { return same }
            throw SoundError.duplicate(same.name)
        }
        // 混音音频对得上就够了，用 .f32 重连时不要求原件还在。
        if let expected = asset.originalHash, !isRaw {
            guard expected == originalHash else { throw SoundError.mismatch }
            try publish(original, at: directory.appendingPathComponent(expected + ".original"), hash: expected)
        }
        try publish(raw, at: asset.rawURL(in: root), hash: hash)
        try check(asset, root: root)
        if replacing == nil {
            var assets = try SoundFiles.index(directory)
            assets.append(asset)
            try SoundFiles.save(assets, in: directory)
        }
        NotificationCenter.default.post(name: Self.changed, object: root)
        return asset
    }

    /// 目标已是同样内容时不覆盖：播放器可能正开着它。
    func publish(_ source: URL, at destination: URL, hash: String) throws {
        if (try? digest(destination)) == hash { return }
        guard rename(source.path, destination.path) == 0 else { throw SoundError.invalid }
    }
}
