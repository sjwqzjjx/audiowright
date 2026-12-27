// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

struct SoundReference: Hashable, Sendable {
    let fingerprint: String
    let kind: String
    let frames: Int64

    init(fingerprint: String, kind: String, frames: Int64) {
        self.fingerprint = fingerprint
        self.kind = kind
        self.frames = frames
    }

    init(_ asset: SoundAsset) {
        self.init(fingerprint: asset.fingerprint, kind: asset.kind, frames: asset.frames)
    }
}

enum SoundShare {
    /// 用到了、但文件损坏或缺失、不能随副本带走的素材名。
    static func damaged(in source: URL, references: [SoundReference]) throws -> [String] {
        guard !references.isEmpty,
              FileManager.default.fileExists(atPath: source.appendingPathComponent("sounds").path) else { return [] }
        let used = Set(references)
        return try SoundFiles.index(SoundFiles.folder(source, create: false)).filter {
            used.contains(SoundReference($0)) && (try? SoundFiles.check($0, root: source)) == nil && !canRebuild($0)
        }.map(\.name)
    }

    /// 应用里还有同一版内置素材的原件时，坏文件可以重做；内置素材库里的，对方可以重新下载。
    private static func canRebuild(_ asset: SoundAsset) -> Bool {
        if BuiltinSound.isBuiltin(asset.id) { return BuiltinSounds.shared[SoundReference(asset)] != nil }
        guard let preset = SoundPreset.allCases.first(where: { $0.id == asset.id }) else { return false }
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: folder) }
        return (try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false)) != nil
            && (try? preset.create(in: folder, expected: asset.fingerprint)) != nil
    }

    /// 只从导出快照中的实际引用取交集。目标是尚未发布的临时项目。
    /// 内置 CC0 素材只要用到就带上，其余要用户勾选。
    @discardableResult
    static func copy(from source: URL, to destination: URL, selected: Set<String>,
                     references: [SoundReference]) throws -> Int {
        guard !references.isEmpty,
              FileManager.default.fileExists(atPath: source.appendingPathComponent("sounds").path) else { return 0 }
        let directory = try SoundFiles.folder(source, create: false)
        let used = Set(references)
        let assets = try SoundFiles.index(directory).filter {
            (selected.contains($0.id) || SoundPreset.isBuiltin($0.id) || BuiltinSound.isBuiltin($0.id)) && used.contains(SoundReference($0))
        }
        guard !assets.isEmpty else { return 0 }
        let target = try SoundFiles.folder(destination)
        var shared: [SoundAsset] = []
        var copied = Set<String>()
        for var asset in assets {
            try Task.checkCancellation()
            guard asset.shareable else { throw SoundError.permission }
            guard SoundFiles.isPublic([asset.id, asset.name, asset.license, asset.credit] + asset.tags) else {
                throw SoundError.localPath
            }
            if copied.insert(asset.fingerprint).inserted {
                guard try transfer(asset, from: source, to: destination) else {
                    // 应用里已经没有这一版内置素材：不带，对方那里会提示缺素材。
                    copied.remove(asset.fingerprint)
                    continue
                }
            }
            asset.originalHash = nil
            asset.source = "项目分享"
            asset.generation = nil
            asset.problem = nil
            asset.originalProblem = nil
            // 接收者没有默认转授权，CC0 内置音除外。
            asset.shareable = asset.license == "CC0 1.0"
            try SoundFiles.check(asset, root: destination)
            shared.append(asset)
        }
        try SoundFiles.save(shared, in: target)
        return shared.count
    }

    /// 复制一份混音音频。内置素材的文件坏了就用应用里的原件重做，做不出来返回 false。
    private static func transfer(_ asset: SoundAsset, from source: URL, to destination: URL) throws -> Bool {
        let file = asset.rawURL(in: destination)
        // 目标写不进去是磁盘问题，不算素材损坏。
        let output = try SoundFiles.output(file)
        do {
            defer { try? output.close() }
            let hash = try SoundFiles.digest(asset.rawURL(in: source), bytes: asset.frames * 8, writing: output)
            guard hash == asset.fingerprint else { throw SoundError.mismatch }
            return true
        } catch is SoundError {
            try? FileManager.default.removeItem(at: file)
            if BuiltinSound.isBuiltin(asset.id) { return false }
            guard let preset = SoundPreset.allCases.first(where: { $0.id == asset.id }) else {
                throw SoundError.damaged(asset.name)
            }
            do {
                _ = try preset.create(in: file.deletingLastPathComponent(), expected: asset.fingerprint)
                return true
            } catch SoundError.mismatch { return false }
        }
    }
}
