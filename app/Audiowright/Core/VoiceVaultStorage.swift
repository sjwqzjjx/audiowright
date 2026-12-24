// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import CryptoKit
import Foundation

/// 声音库的存储状况，供界面提示和恢复入口使用。
struct VoiceVaultHealth: Equatable, Sendable {
    /// 撤销记录的正本和备份都读不出：在重建之前拒绝一切克隆和导入。
    var ledgerLost = false
    /// 索引曾损坏，当前列表来自备份或逐条抢救。
    var recovered = false
    /// 读不出、已跳过的声音条数。
    var dropped = 0
    /// 目录里没有任何声音引用的素材文件数（索引丢失后可能留下）。
    var unlisted = 0
    /// 撤销记录曾经丢失、现在用备份恢复：这些声音可能在备份之后撤销过，用户逐个确认之前不可用。
    var unconfirmed: [String] = []
}

/// 索引和撤销记录各存正本与备份。先写备份再写正本，所以备份不会比正本旧。
struct VoiceVaultStorage: Sendable {
    let root: URL

    struct Contents {
        var voices: [VoiceManifest] = []
        var revoked: [String: Date] = [:]
        var health = VoiceVaultHealth()
        /// 撤销记录的正本和备份都完好。缺一份时下次保存会补齐。
        var ledgerComplete = true
    }

    var indexURL: URL { root.appendingPathComponent("index.json") }
    var indexBackupURL: URL { root.appendingPathComponent("index.backup.json") }
    var damagedURL: URL { root.appendingPathComponent("index.damaged.json") }
    var ledgerURL: URL { root.appendingPathComponent("revocations.json") }
    var ledgerBackupURL: URL { root.appendingPathComponent("revocations.backup.json") }
    private static let indexLimit = 32 * 1024 * 1024

    // MARK: 读取

    /// 撤销单独持久化，恢复旧目录清单不能恢复许可。有内容的库缺少撤销记录时按“全部不可用”处理。
    func load() throws -> Contents {
        let fm = FileManager.default
        guard fm.fileExists(atPath: root.path) else {
            guard !isOffline else { throw VoiceVaultError.offline }
            return try applyRecheck(to: Contents())
        }
        guard try root.resourceValues(forKeys: [.isSymbolicLinkKey]).isSymbolicLink == false
        else { throw VoiceVaultError.storage }
        let names = Set(try fm.contentsOfDirectory(atPath: root.path))
        let assets = names.filter(VoiceManifest.isDigest)
        let known = [indexURL, indexBackupURL, ledgerURL, ledgerBackupURL].map(\.lastPathComponent)
        // 只有没写完的临时文件等杂物：还没有保存过声音。
        guard !assets.isEmpty || known.contains(where: names.contains) else { return try applyRecheck(to: Contents()) }

        var result = try catalog(names)
        // 备份可能刚写好、正本还没换上：两份都算数，撤销只增不减。
        let ledgers = try snapshots([String: Date].self, from: [ledgerURL, ledgerBackupURL])
        result.health.ledgerLost = ledgers.isEmpty
        result.ledgerComplete = ledgers.count == 2
        let copies = [indexURL, indexBackupURL].map(revokedCopy)
        result.revoked = (ledgers + copies).reduce(into: [:]) { all, one in all.merge(one) { min($0, $1) } }
        result.health.unlisted = assets.subtracting(result.voices.flatMap(\.digests)).count
        return try applyRecheck(to: result)
    }

    private func catalog(_ names: Set<String>) throws -> Contents {
        if let main = try snapshot([VoiceManifest].self, from: indexURL) {
            let valid = main.filter { (try? $0.validate()) != nil }
            return Contents(voices: valid, health: VoiceVaultHealth(dropped: main.count - valid.count))
        }
        guard names.contains(indexURL.lastPathComponent) || names.contains(indexBackupURL.lastPathComponent)
        else { return Contents() }
        // 两份都不完整、又有一份只是暂时读不出：先报错，不拿残缺的内容覆盖它
        _ = try snapshots([VoiceManifest].self, from: [indexURL, indexBackupURL])
        // 正本坏了：以备份为准，再补上正本里还能逐条核对的声音。
        let main = salvage(indexURL)
        let backup = salvage(indexBackupURL)
        var voices = backup.voices
        for item in main.voices where !voices.contains(where: { $0.uuid == item.uuid && $0.revision == item.revision }) {
            voices.append(item)
        }
        let dropped = max(0, max(main.total, backup.total) - voices.count)
        return Contents(voices: voices, health: VoiceVaultHealth(recovered: true, dropped: dropped))
    }

    /// 逐条解码和校验，坏的一条不影响其他声音。素材仍按摘要核对，不会因此放行被改过的录音。
    private func salvage(_ url: URL) -> (voices: [VoiceManifest], total: Int) {
        guard let data = try? Self.read(url, limit: Self.indexLimit),
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let items = object["value"] as? [Any] else { return ([], 0) }
        let voices = items.compactMap { item -> VoiceManifest? in
            guard JSONSerialization.isValidJSONObject(item),
                  let bytes = try? JSONSerialization.data(withJSONObject: item),
                  let manifest = try? JSONDecoder().decode(VoiceManifest.self, from: bytes),
                  (try? manifest.validate()) != nil else { return nil }
            return manifest
        }
        return (voices, items.count)
    }

    /// 索引里附带的撤销副本。撤销记录被旧备份替换时，靠它认出备份之后的撤销；索引校验不过也尽量读。
    private func revokedCopy(_ url: URL) -> [String: Date] {
        guard let data = try? Self.read(url, limit: Self.indexLimit),
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let copy = object["revoked"] as? [String: Double] else { return [:] }
        return copy.mapValues(Date.init(timeIntervalSinceReferenceDate:))
    }

    private struct Version: Decodable { let version: Int }

    private struct Snapshot<Value: Codable>: Codable {
        let version: Int
        let checksum: String
        let value: Value
        /// 只有索引带这一项，见 `revokedCopy`。
        var revoked: [String: Date]?

        static func checksum(_ value: Value) throws -> String {
            let encoder = JSONEncoder()
            encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
            return VoiceManifest.hash(try encoder.encode(value))
        }
    }

    /// 缺失或损坏返回 nil。由更新版本的 App 写入的索引不能当作损坏去覆盖。
    private func snapshot<T: Codable>(_ type: T.Type, from url: URL) throws -> T? {
        guard let data = try? Self.read(url, limit: Self.indexLimit) else { return nil }
        return try decode(type, from: data)
    }

    private func decode<T: Codable>(_ type: T.Type, from data: Data) throws -> T? {
        if let header = try? JSONDecoder().decode(Version.self, from: data), header.version > 1 {
            throw VoiceVaultError.storage
        }
        guard let snapshot = try? JSONDecoder().decode(Snapshot<T>.self, from: data), snapshot.version == 1,
              try Snapshot.checksum(snapshot.value) == snapshot.checksum else { return nil }
        return snapshot.value
    }

    /// 逐份读取，丢开缺失和损坏的。一份都没读成、其中又有暂时读不出的（没有权限、磁盘出错、
    /// 打开的文件太多）就报错：这不是损坏，不能据此判定记录丢失。
    private func snapshots<T: Codable>(_ type: T.Type, from urls: [URL]) throws -> [T] {
        var unreadable = false
        let found = try urls.compactMap { url -> T? in
            let data: Data
            do { data = try Self.read(url, limit: Self.indexLimit) } catch VoiceVaultError.storage {
                unreadable = true
                return nil
            } catch { return nil }
            return try decode(type, from: data)
        }
        if found.isEmpty, unreadable { throw VoiceVaultError.storage }
        return found
    }

    // MARK: 写入

    func createDirectory() throws {
        guard !FileManager.default.fileExists(atPath: root.path) else { return }
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true,
                                                attributes: [.posixPermissions: 0o700])
    }

    /// 覆盖损坏的索引之前留一份原样，便于人工找回。彻底删除素材时一并删掉。
    func publish(_ voices: [VoiceManifest], revoked: [String: Date], over current: VoiceVaultHealth) throws {
        if current.recovered || current.dropped > 0, let raw = try? Self.read(indexURL, limit: Self.indexLimit) {
            try Self.writePrivate(raw, to: damagedURL)
        }
        try write(voices, revoked: revoked, to: indexBackupURL)
        try write(voices, revoked: revoked, to: indexURL)
    }

    func publish(revoked: [String: Date]) throws {
        try write(revoked, to: ledgerBackupURL)
        try write(revoked, to: ledgerURL)
    }

    /// 撤销记录全坏时，从残留的字节里尽量找回已撤销的摘要和声音编号。
    func residualRevocations() -> Set<String> {
        let texts = [ledgerURL, ledgerBackupURL].compactMap { url in
            (try? Self.read(url, limit: Self.indexLimit)).map { String(decoding: $0, as: UTF8.self) }
        }
        let keys = texts.flatMap { text in
            text.matches(of: /[0-9a-f]{64}|[0-9A-F]{8}(?:-[0-9A-F]{4}){3}-[0-9A-F]{12}/).map { String($0.output) }
        }
        return Set(keys)
    }

    private func write<T: Codable>(_ value: T, revoked: [String: Date]? = nil, to url: URL) throws {
        let snapshot = try Snapshot(version: 1, checksum: Snapshot.checksum(value), value: value, revoked: revoked)
        let data = try JSONEncoder().encode(snapshot)
        guard data.count <= Self.indexLimit else { throw VoiceVaultError.storage }
        try Self.writePrivate(data, to: url)
    }

    // MARK: 删除

    /// 删除素材文件，以及没写完的临时文件和损坏索引的副本（都可能含有录音或文字稿）。
    /// 有一个删不掉就报错，由调用方保留条目以便重试。
    /// `keepsDamagedIndex`：删的不是用户的声音时，留着损坏索引的副本以便人工找回。
    func remove(_ digests: Set<String>, keepsDamagedIndex: Bool = false) throws {
        let fm = FileManager.default
        let names = try fm.contentsOfDirectory(atPath: root.path)
        let extra = names.filter { $0.hasPrefix(".") && $0.hasSuffix(".tmp") }
            + (keepsDamagedIndex ? [] : [damagedURL.lastPathComponent])
        for name in digests.union(extra) where names.contains(name) {
            guard unlink(root.appendingPathComponent(name).path) == 0 || errno == ENOENT
            else { throw VoiceVaultError.erase }
        }
        Self.syncDirectory(root)
    }

    func assetNames() throws -> Set<String> {
        Set(try FileManager.default.contentsOfDirectory(atPath: root.path).filter(VoiceManifest.isDigest))
    }

    // MARK: 文件读写

    /// 从创建临时文件起即限制为本人读写，写到磁盘后同目录原子替换，不跟随目标符号链接。
    static func writePrivate(_ data: Data, to url: URL) throws {
        let directory = url.deletingLastPathComponent()
        let temporary = directory.appendingPathComponent(".\(UUID().uuidString).tmp")
        let fd = open(temporary.path, O_WRONLY | O_CREAT | O_EXCL | O_CLOEXEC, 0o600)
        guard fd >= 0 else { throw VoiceVaultError.storage }
        let file = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        do {
            try file.write(contentsOf: data)
            // 个别文件系统不支持 F_FULLFSYNC，退回 fsync。
            guard fcntl(fd, F_FULLFSYNC) == 0 || fsync(fd) == 0 else { throw VoiceVaultError.storage }
            try file.close()
            guard rename(temporary.path, url.path) == 0 else { throw VoiceVaultError.storage }
        } catch {
            unlink(temporary.path)
            throw error
        }
        syncDirectory(directory)
    }

    /// 让改名和删除本身也落盘。内容此前已经写好，这一步失败只影响断电后的可见性。
    private static func syncDirectory(_ url: URL) {
        let fd = open(url.path, O_RDONLY | O_DIRECTORY | O_CLOEXEC)
        guard fd >= 0 else { return }
        fsync(fd)
        close(fd)
    }

    /// 在同一个文件描述符上核对类型、大小和读取上限，拒绝符号链接、管道和设备。
    static func read(_ url: URL, limit: Int) throws -> Data {
        let (file, info) = try openRegular(url, limit: limit)
        defer { try? file.close() }
        let data: Data?
        do { data = try file.read(upToCount: Int(info.st_size)) } catch { throw VoiceVaultError.storage }
        guard let data, data.count == info.st_size else { throw VoiceVaultError.invalid }
        return data
    }

    private static func openRegular(_ url: URL, limit: Int) throws -> (FileHandle, stat) {
        guard url.isFileURL else { throw VoiceVaultError.invalid }
        let fd = open(url.path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK)
        guard fd >= 0 else {
            throw [ENOENT, ENOTDIR, ELOOP].contains(errno) ? VoiceVaultError.missing : VoiceVaultError.storage
        }
        let file = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        var info = stat()
        guard fstat(fd, &info) == 0, (info.st_mode & S_IFMT) == S_IFREG, info.st_size > 0, info.st_size <= limit
        else { throw VoiceVaultError.invalid }
        return (file, info)
    }

    // MARK: 素材核对

    /// 文件的身份：改写、替换都会改变其中至少一项（ctime 不能随意设置）。
    private struct Stamp: Hashable {
        let path: String
        let device: Int32
        let inode: UInt64
        let size: Int64
        let modified: [Int]
        let changed: [Int]

        init(_ path: String, _ info: stat) {
            self.path = path
            device = info.st_dev
            inode = info.st_ino
            size = info.st_size
            modified = [info.st_mtimespec.tv_sec, info.st_mtimespec.tv_nsec]
            changed = [info.st_ctimespec.tv_sec, info.st_ctimespec.tv_nsec]
        }
    }

    /// 已核对过摘要的文件。只在 `VoiceVault` 的锁内访问。
    nonisolated(unsafe) private static var verified: Set<Stamp> = []
    private static let verifiedLimit = 4096

    /// 原件最大 128 MB，不能每合成一句都重读。首次分块算摘要，之后文件没变就只查一次状态。
    func isIntact(_ hash: String, limit: Int) -> Bool {
        let url = root.appendingPathComponent(hash)
        guard let (file, info) = try? Self.openRegular(url, limit: limit) else { return false }
        defer { try? file.close() }
        let stamp = Stamp(url.path, info)
        if Self.verified.contains(stamp) { return true }
        var digest = SHA256()
        while let chunk = try? file.read(upToCount: 1 << 20), !chunk.isEmpty { digest.update(data: chunk) }
        guard VoiceManifest.hex(digest.finalize()) == hash else { return false }
        if Self.verified.count >= Self.verifiedLimit { Self.verified.removeAll() }
        Self.verified.insert(stamp)
        return true
    }
}
