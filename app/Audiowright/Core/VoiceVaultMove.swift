// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import os

/// 换位置的结果。后三种的地址是原来的声音库。
enum VoiceVaultMove: Equatable, Sendable {
    case moved
    /// 新位置本来就有声音库：改用它，两边都不动。
    case existing(URL)
    /// 已经搬过去，但原来的没能删掉。
    case leftover(URL)
    /// 原来的磁盘没接上，搬不了，只换位置。
    case unreachable(URL)

    var notice: String? {
        switch self {
        case .moved: nil
        case .existing(let url): "新位置原来就有声音库，已改用它。之前的声音还在：\(url.path)"
        case .leftover(let url): "声音库已搬到新位置，但原来的文件没能删掉：\(url.path)"
        case .unreachable(let url): "原来的磁盘没有连接，声音库没有搬过来：\(url.path)。接上磁盘后，把位置改回去就能继续使用。"
        }
    }
}

extension VoiceVault {
    private static let folderName = "VoiceVault"

    /// 用户选的文件夹 → 声音库的位置。直接选中已有的声音库文件夹时就用它。
    static func location(in folder: URL) -> URL {
        folder.lastPathComponent == folderName ? folder : folder.appendingPathComponent(folderName, isDirectory: true)
    }

    /// 旧版本固定存在这里。
    private static let former = URL.applicationSupportDirectory
        .appending(path: "Audiowright/VoiceVault", directoryHint: .isDirectory)

    /// 界面冒烟和测试宿主用临时目录，不碰用户的声音。
    static func makeShared() -> VoiceVault {
        guard LaunchOptions().smoke == nil, !LaunchOptions.isTestHost else {
            return VoiceVault(root: FileManager.default.temporaryDirectory
                .appendingPathComponent("aw-voices-\(ProcessInfo.processInfo.processIdentifier)/VoiceVault"))
        }
        return VoiceVault(root: AppSettings.savedVoiceVault(), former: former)
    }
}

extension VoiceVaultStorage {
    private static let log = Logger(subsystem: "Audiowright", category: "VoiceVault")

    var exists: Bool { FileManager.default.fileExists(atPath: root.path) }

    /// 所在的外置盘没有接上。这时目录不存在，但不能当成空的声音库。
    var isOffline: Bool { ReleaseStorage.isDisconnected(root) }

    /// 目录里有没有保存过东西。空目录和杂物不算；目录在但读不出时报错，不能当成空的。
    func isOccupied() throws -> Bool {
        guard exists else { return false }
        let known = [indexURL, indexBackupURL, ledgerURL, ledgerBackupURL].map(\.lastPathComponent)
        return try FileManager.default.contentsOfDirectory(atPath: root.path)
            .contains { known.contains($0) || VoiceManifest.isDigest($0) }
    }

    func relocate(to target: VoiceVaultStorage) throws -> VoiceVaultMove {
        guard !target.isOffline else { throw VoiceVaultError.offline }
        guard !target.root.standardizedFileURL.path.hasPrefix(root.standardizedFileURL.path + "/")
        else { throw VoiceVaultError.nested }
        guard !isOffline else { return .unreachable(root) }
        guard try isOccupied() else { return .moved }
        guard try !target.isOccupied() else { return .existing(root) }
        return try move(to: target) ? .moved : .leftover(root)
    }

    /// 同一磁盘直接改名；跨磁盘先复制到临时目录，逐个核对后换上，最后才删原来的。
    /// 返回 false 表示原来的没能删干净。中途出错时原来的保持不变。
    func move(to target: VoiceVaultStorage, copying: Bool = false) throws -> Bool {
        let fm = FileManager.default
        guard try root.resourceValues(forKeys: [.isSymbolicLinkKey]).isSymbolicLink == false
        else { throw VoiceVaultError.storage }
        try fm.createDirectory(at: target.root.deletingLastPathComponent(), withIntermediateDirectories: true)
        // 标记要先到：晚于声音库的话，中断后会漏掉“需要重新确认”。
        let mark = try recheck()
        if let mark { try target.write(mark) }
        do {
            let failure = copying ? EXDEV : rename(root.path, target.root.path) == 0 ? 0 : errno
            if failure != 0 {
                guard [EXDEV, ENOTEMPTY, EEXIST].contains(failure) else { throw VoiceVaultError.storage }
                try copy(to: target)
            }
        } catch {
            if mark != nil { try? target.removeRecheck() }
            throw error
        }
        do {
            if exists { try fm.removeItem(at: root) }
            if mark != nil { try removeRecheck() }
            return true
        } catch {
            Self.log.error("原来的声音库没能删掉：\(error.localizedDescription, privacy: .public)")
            return false
        }
    }

    private func copy(to target: VoiceVaultStorage) throws {
        let fm = FileManager.default
        let staging = target.root.deletingLastPathComponent().appendingPathComponent(".VoiceVault-\(UUID().uuidString)")
        defer { try? fm.removeItem(at: staging) }
        try fm.createDirectory(at: staging, withIntermediateDirectories: false, attributes: [.posixPermissions: 0o700])
        // 没写完的临时文件和访达留下的隐藏文件不带走。
        for name in try fm.contentsOfDirectory(atPath: root.path) where !name.hasPrefix(".") {
            let source = root.appendingPathComponent(name), copy = staging.appendingPathComponent(name)
            try fm.copyItem(at: source, to: copy)
            guard fm.contentsEqual(atPath: source.path, andPath: copy.path) else { throw VoiceVaultError.storage }
        }
        // 目标里只可能有访达留下的杂物，见 `isOccupied`。
        if target.exists {
            guard try !target.isOccupied() else { throw VoiceVaultError.storage }
            let aside = staging.appendingPathExtension("old")
            try fm.moveItem(at: target.root, to: aside)
            do { try fm.moveItem(at: staging, to: target.root) } catch {
                try? fm.moveItem(at: aside, to: target.root)
                throw error
            }
            // 不认识的文件不替用户删：放回新目录里。
            for name in try fm.contentsOfDirectory(atPath: aside.path) {
                try? fm.moveItem(at: aside.appendingPathComponent(name), to: target.root.appendingPathComponent(name))
            }
            rmdir(aside.path)
        } else {
            try fm.moveItem(at: staging, to: target.root)
        }
    }
}

extension AppModel {
    /// 更改声音库的位置，已有的声音一起搬过去。没搬成就不改设置，两者始终一致。
    func changeVoiceVault(to url: URL, vault: VoiceVault = .shared) async {
        guard !movingVoices else { return }
        movingVoices = true
        voicesNotice = nil
        defer { movingVoices = false }
        do {
            let result = try await Task.detached { try vault.relocate(to: url) }.value
            settings.voiceVault = url
            voicesNotice = result.notice
        } catch {
            voicesNotice = "声音库的位置没有更改：\(error.localizedDescription)"
            return
        }
        do { try await voiceStudio.refresh() } catch {
            voicesNotice = "声音库读取失败：\(error.localizedDescription)"
        }
    }
}
