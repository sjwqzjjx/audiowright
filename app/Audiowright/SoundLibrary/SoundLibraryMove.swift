// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

/// 公共素材库换位置的结果。
enum SoundMove: Equatable, Sendable {
    /// 已经在新位置，原来的没有留下音频。
    case moved
    /// 跨磁盘复制好了，换好设置后再删原来的。
    case copied
    /// 新位置本来就有素材库：改用它，两边都不动。
    case existing
    /// 原来的磁盘没接上，搬不了，只换位置。
    case unreachable
}

enum SoundMoveFailure: LocalizedError {
    case nested, occupied, copy, busy, moving, space(String)

    var errorDescription: String? {
        switch self {
        case .nested: "新位置在原来的素材库里面，请选别的文件夹。"
        case .occupied: "那里的 sounds 文件夹里有别的文件，请选别的文件夹。"
        case .copy: "复制后的文件和原来的不一致。"
        case .busy: "正在下载素材，请等下载完成或停止后再换位置。"
        case .moving: "正在搬移素材库，请稍后再试。"
        case .space(let text): "新位置的磁盘空间不足，还差 \(text)。"
        }
    }
}

extension SoundLibrary {
    private static let folderName = "SoundLibrary"
    private static let staging = ".sounds-moving-"
    private static let spare: Int64 = 200 << 20

    /// 用户选的文件夹 → 素材库的位置。直接选中已有的素材库文件夹时就用它。
    static func location(in folder: URL) -> URL {
        let url = folder.lastPathComponent == folderName ? folder : folder.appendingPathComponent(folderName)
        return URL(fileURLWithPath: url.standardizedFileURL.path, isDirectory: true)
    }

    /// 把全部素材搬到新位置。同一磁盘直接改名；跨磁盘先复制到临时目录，逐个核对后换上。
    /// 中途出错时原来的保持不变。整个过程占住素材库，别的读写排在后面。
    func transfer(from old: URL, to new: URL, copying: Bool = false) throws -> SoundMove {
        let fm = FileManager.default
        guard !ReleaseStorage.isDisconnected(new) else { throw SoundError.offline }
        guard !(new.standardizedFileURL.path + "/").hasPrefix(old.standardizedFileURL.path + "/") else {
            throw SoundMoveFailure.nested
        }
        let target = new.appendingPathComponent("sounds", isDirectory: true)
        if fm.fileExists(atPath: target.appendingPathComponent("index.json").path) {
            _ = try SoundFiles.index(SoundFiles.folder(new, create: false))
            return ReleaseStorage.isDisconnected(old) ? .unreachable : .existing
        }
        if fm.fileExists(atPath: target.path) {
            // 只允许访达留下的隐藏文件，别的不替用户删。
            guard try fm.contentsOfDirectory(atPath: target.path).allSatisfy({ $0 == ".DS_Store" }) else {
                throw SoundMoveFailure.occupied
            }
            try fm.removeItem(at: target)
        }
        try fm.createDirectory(at: new, withIntermediateDirectories: true)
        guard !ReleaseStorage.isDisconnected(old) else { return .unreachable }
        guard fm.fileExists(atPath: old.appendingPathComponent("sounds").path) else { return .moved }
        let source = try SoundFiles.folder(old, create: false)
        let failure = copying ? EXDEV : rename(source.path, target.path) == 0 ? 0 : errno
        if failure == 0 {
            rmdir(old.path)
            return .moved
        }
        guard failure == EXDEV else { throw POSIXError(POSIXErrorCode(rawValue: failure) ?? .EIO) }
        try copy(source, to: target, in: new)
        return .copied
    }

    private func copy(_ source: URL, to target: URL, in root: URL) throws {
        let fm = FileManager.default
        // 上次复制到一半退出留下的，先清掉。
        for name in try fm.contentsOfDirectory(atPath: root.path) where name.hasPrefix(Self.staging) {
            try fm.removeItem(at: root.appendingPathComponent(name))
        }
        let need = ReleaseStorage.size(source) + Self.spare
        if let free = ReleaseStorage.volume(at: root).available, free < need {
            throw SoundMoveFailure.space(ByteCountFormatter.string(fromByteCount: need - free, countStyle: .file))
        }
        let staging = root.appendingPathComponent(Self.staging + UUID().uuidString, isDirectory: true)
        defer { try? fm.removeItem(at: staging) }
        try fm.createDirectory(at: staging, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        for name in try fm.contentsOfDirectory(atPath: source.path) where !name.hasPrefix(".") {
            let from = source.appendingPathComponent(name), to = staging.appendingPathComponent(name)
            try fm.copyItem(at: from, to: to)
            guard fm.contentsEqual(atPath: from.path, andPath: to.path) else { throw SoundMoveFailure.copy }
        }
        try fm.moveItem(at: staging, to: target)
    }

    /// 复制到新位置、换好设置以后，删掉原来的。
    func discard(_ root: URL) throws {
        try FileManager.default.removeItem(at: SoundFiles.folder(root, create: false))
        rmdir(root.path)
    }
}

extension AppModel {
    /// 更改公共素材库的位置，已有的素材一起搬过去。没搬成就不改设置，两者始终一致。
    func changeSoundLibrary(to new: URL, sounds: SoundLibrary = .shared, store: BuiltinSoundStore? = nil,
                            copying: Bool = false) async {
        let store = store ?? .shared, old = settings.soundLibrary
        guard !movingSounds, new.standardizedFileURL.path != old.standardizedFileURL.path else { return }
        movingSounds = true
        soundsNotice = nil
        defer { movingSounds = false }
        do {
            try await store.relocate {
                let result = try await sounds.transfer(from: old, to: new, copying: copying)
                settings.soundLibrary = new
                switch result {
                case .moved: break
                case .copied:
                    do { try await sounds.discard(old) } catch {
                        soundsNotice = "素材库已搬到新位置，但原来的文件没能删掉：\(old.path)"
                    }
                case .existing: soundsNotice = "新位置原来就有素材库，已改用它。之前的素材还在：\(old.path)"
                case .unreachable:
                    soundsNotice = "原来的磁盘没有连接，素材没有搬过来：\(old.path)。接上磁盘后，把位置改回去就能继续使用。"
                }
                return new
            }
            NotificationCenter.default.post(name: SoundLibrary.changed, object: new)
        } catch {
            soundsNotice = "素材库的位置没有更改：\(error.localizedDescription)"
        }
    }

    /// 搬移期间生成好的素材等搬完再存，免得写进旧位置。
    func waitForSoundMove() async {
        while movingSounds { try? await Task.sleep(for: .milliseconds(200)) }
    }
}
