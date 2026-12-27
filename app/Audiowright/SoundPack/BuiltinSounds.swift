// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import CryptoKit
import Foundation

/// 内置素材库里的一个素材。目录随 App 自带，音频要下载。发布后内容和编号不变。
struct BuiltinSound: Codable, Identifiable, Hashable, Sendable {
    let id: String
    let kind: String
    let group: String
    let name: String
    let tags: [String]
    let frames: Int64
    let channels: Int
    let bytes: Int64
    let sha256: String
    /// 转成混音用的 48 kHz 立体声 Float32 后的摘要，也就是素材的指纹。
    let fingerprint: String
    let model: String

    private static let prefix = "cc0-lib-"
    static let license = "CC0 1.0"
    static let source = "内置素材库（AI 生成）"

    /// 装好后的素材编号。用户导入的是 UUID，不会相同。
    var assetID: String { Self.prefix + id }
    static func isBuiltin(_ assetID: String) -> Bool { assetID.hasPrefix(prefix) }

    var reference: SoundReference { SoundReference(fingerprint: fingerprint, kind: kind, frames: frames) }
    var duration: Double { Double(frames) / 48_000 }
    /// 在本机占用的空间，立体声 Float32。
    var installedBytes: Int64 { frames * 8 }

    var asset: SoundAsset {
        SoundAsset(id: assetID, name: name, kind: kind, frames: frames, fingerprint: fingerprint, tags: tags,
                   originalRate: 48_000, originalChannels: channels, source: Self.source, originalHash: nil,
                   license: Self.license, credit: nil, shareable: true, generation: nil)
    }
}

enum BuiltinSoundFailure: LocalizedError {
    case damaged, missing, offline, address, space(String), conflict(String)

    var errorDescription: String? {
        switch self {
        case .damaged: "素材文件校验失败，没有安装。"
        case .missing: "下载地址里没有这个素材。"
        case .offline: "网络连接失败，请检查网络后重试。"
        case .address: "请使用不带账号密码的 HTTPS 下载地址。"
        case .space(let text): "磁盘空间不足，还差 \(text)，没有开始下载。"
        case .conflict(let name): "素材「\(name)」占用了相同的编号，但内容不同，没有覆盖它。"
        }
    }
}

/// 随 App 自带的目录。
struct BuiltinSounds: Sendable {
    static let shared = load()

    let sounds: [BuiltinSound]
    /// 类别 → 下载地址，后接“编号.flac”。
    let releases: [String: String]
    /// 自动建议的事件 → 首选素材编号。
    let defaults: [String: String]
    private let byAsset: [String: Int]
    private let byReference: [SoundReference: Int]

    init(sounds: [BuiltinSound], releases: [String: String], defaults: [String: String] = [:]) {
        self.sounds = sounds
        self.releases = releases
        self.defaults = defaults
        byAsset = Dictionary(sounds.enumerated().map { ($1.assetID, $0) }, uniquingKeysWith: { first, _ in first })
        byReference = Dictionary(sounds.enumerated().map { ($1.reference, $0) }, uniquingKeysWith: { first, _ in first })
    }

    subscript(assetID: String) -> BuiltinSound? { byAsset[assetID].map { sounds[$0] } }
    subscript(reference: SoundReference) -> BuiltinSound? { byReference[reference].map { sounds[$0] } }

    func groups(kind: String) -> [String] {
        var seen = Set<String>()
        return sounds.filter { (kind.isEmpty || $0.kind == kind) && seen.insert($0.group).inserted }.map(\.group)
    }

    func filter(kind: String, group: String, text: String) -> [BuiltinSound] {
        sounds.filter {
            (kind.isEmpty || $0.kind == kind) && (group.isEmpty || $0.group == group) && $0.asset.matches(text)
        }
    }

    /// 与事件对应的素材，首选排在最前。
    func matches(event: String, kind: String) -> [BuiltinSound] {
        let found = sounds.filter { $0.kind == kind && $0.tags.contains(event) }
        guard let first = defaults[event], let at = found.firstIndex(where: { $0.id == first }) else { return found }
        return [found[at]] + found[..<at] + found[(at + 1)...]
    }

    private struct File: Decodable {
        let version: Int
        let releases: [String: String]
        let defaults: [String: String]
        let sounds: [BuiltinSound]
    }

    private static func load() -> BuiltinSounds {
        guard let url = Bundle.main.url(forResource: "builtin-sounds", withExtension: "json"),
              let data = try? Data(contentsOf: url), let file = try? JSONDecoder().decode(File.self, from: data),
              file.version == 1 else {
            assertionFailure("内置素材目录读不出")
            return BuiltinSounds(sounds: [], releases: [:])
        }
        return BuiltinSounds(sounds: file.sounds, releases: file.releases, defaults: file.defaults)
    }
}

extension SoundLibrary {
    /// 核对下载的文件，转成混音格式后放进公共素材库。不留原件，坏了可以重新下载。
    /// 不发 `changed`：公共库列表不显示这些素材，批量下载时也不用反复刷新。
    func install(_ sound: BuiltinSound, file: Data, root: URL) throws -> SoundAsset {
        guard file.count == sound.bytes, SoundFiles.hex(SHA256.hash(data: file)) == sound.sha256 else {
            throw BuiltinSoundFailure.damaged
        }
        guard !ReleaseStorage.isDisconnected(root) else { throw SoundError.offline }
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        return try add(sound, to: root) { directory, raw in
            let packed = directory.appendingPathComponent(UUID().uuidString + ".flac")
            defer { try? FileManager.default.removeItem(at: packed) }
            try file.write(to: packed, options: .withoutOverwriting)
            _ = try SoundAudio.convert(packed, to: raw)
        }
    }

    /// 把公共素材库里装好的一份复制进项目；项目里那份坏了或丢了也用它修好，不用联网。
    func adopt(_ sound: BuiltinSound, from source: URL, to project: URL) throws -> SoundAsset {
        if let own = installed(sound, root: project) { return own }
        let asset = try add(sound, to: project) { _, raw in
            try FileManager.default.copyItem(at: sound.asset.rawURL(in: source), to: raw)
        }
        NotificationCenter.default.post(name: Self.changed, object: project)
        return asset
    }

    /// 写出音频、核对指纹、登记到清单。先查编号冲突：清单里编号重复会让整个素材库读不出来。
    private func add(_ sound: BuiltinSound, to root: URL, write: (URL, URL) throws -> Void) throws -> SoundAsset {
        let directory = try SoundFiles.folder(root), assets = try SoundFiles.index(directory)
        let known = assets.first { SoundReference($0) == sound.reference }
        if known == nil, let other = assets.first(where: { $0.id == sound.assetID }) {
            throw BuiltinSoundFailure.conflict(other.name)
        }
        let raw = directory.appendingPathComponent(UUID().uuidString + ".pcm-part")
        defer { try? FileManager.default.removeItem(at: raw) }
        try write(directory, raw)
        guard try SoundFiles.digest(raw, bytes: sound.installedBytes) == sound.fingerprint else {
            throw BuiltinSoundFailure.damaged
        }
        let asset = known ?? sound.asset
        try publish(raw, at: asset.rawURL(in: root), hash: sound.fingerprint)
        if known == nil { try SoundFiles.save(assets + [asset], in: directory) }
        return asset
    }

    /// 素材库里已有且文件完好的内置素材。
    func installed(_ sound: BuiltinSound, root: URL) -> SoundAsset? {
        guard let directory = try? SoundFiles.folder(root, create: false),
              let asset = try? SoundFiles.index(directory).first(where: { SoundReference($0) == sound.reference })
        else { return nil }
        return try? verified(asset, projectURL: root)
    }

    /// 列出文件在、大小对的素材，不逐个算摘要：装满时约 10 GB。真正使用前由 `installed` 核对。
    func present(root: URL) throws -> [SoundAsset] {
        guard !ReleaseStorage.isDisconnected(root) else { throw SoundError.offline }
        guard FileManager.default.fileExists(atPath: root.appendingPathComponent("sounds").path) else { return [] }
        return try SoundFiles.index(SoundFiles.folder(root, create: false)).filter { hasFile($0, root: root) }
    }
}
