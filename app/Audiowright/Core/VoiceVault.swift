// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

/// 同一进程的多个窗口、不同实例共享锁。每次取用重新核对索引和撤销记录，不缓存已授权的参考音。
final class VoiceVault: Sendable {
    static let shared = makeShared()

    private static let lock = NSLock()
    /// 换位置时整个替换。只在锁内访问。
    nonisolated(unsafe) private var storage: VoiceVaultStorage
    /// 还要搬去的位置，第一次使用时搬。只在锁内访问。
    nonisolated(unsafe) private var destination: VoiceVaultStorage?

    /// `former`：以前存放的位置。那里有声音而新位置没有时，第一次使用会搬过来，搬不了就先用原来的。
    init(root: URL, former: URL? = nil) {
        let target = VoiceVaultStorage(root: root)
        if let former = former.map(VoiceVaultStorage.init), (try? former.isOccupied()) == true,
           (try? target.isOccupied()) == false {
            storage = former
            destination = target
        } else {
            storage = target
        }
    }

    /// 连同撤销记录一起搬。出错时继续使用原来的位置。
    func relocate(to root: URL) throws -> VoiceVaultMove {
        try Self.lock.withLock {
            let target = VoiceVaultStorage(root: root)
            guard target.root.standardizedFileURL != storage.root.standardizedFileURL else { return .moved }
            let result = try storage.relocate(to: target)
            storage = target
            destination = nil
            return result
        }
    }

    private func adoptDestination() {
        guard let target = destination else { return }
        destination = nil
        guard (try? storage.relocate(to: target)) != nil else { return }
        storage = target
    }

    private struct Library {
        private(set) var contents: VoiceVaultStorage.Contents
        var voices: [VoiceManifest] { contents.voices }
        var revoked: [String: Date] { contents.revoked }
        var health: VoiceVaultHealth { contents.health }

        func revokedAt(_ m: VoiceManifest) -> Date? { contents.revokedAt(m) }

        func revoking(_ keys: Set<String>, at date: Date) -> Library {
            var next = self
            next.contents.revoked.merge(keys.map { ($0, date) }) { old, _ in old }
            let stopped = Set(voices.filter { next.revokedAt($0) != nil }.map(\.id))
            next.contents.health.unconfirmed = health.unconfirmed.filter { !stopped.contains($0) }
            return next
        }

        func active(_ id: String) throws -> VoiceManifest {
            guard let m = voices.first(where: { $0.id == id }) else {
                throw BuiltinVoices.shared.contains(id) ? VoiceVaultError.notDownloaded : .missing
            }
            guard revokedAt(m) == nil else { throw VoiceVaultError.revoked }
            try requireLedger()
            guard !health.unconfirmed.contains(id) else { throw VoiceVaultError.unconfirmed }
            return m
        }

        /// 不知道撤销过哪些声音时宁可拒绝。
        func requireLedger() throws {
            guard !health.ledgerLost else { throw VoiceVaultError.ledger }
        }

        /// 按声音和音频的关联关系遍历所有修订和别名，包括间接关联的版本。返回编号与音频摘要。
        func linked(to match: VoiceManifest) -> Set<String> {
            var links = [String: [String]]()
            for m in voices {
                let key = m.uuid.uuidString
                links[key, default: []].append(contentsOf: [m.originalHash, m.pcmHash])
                links[m.originalHash, default: []].append(key)
                links[m.pcmHash, default: []].append(key)
            }
            var found = Set<String>(), pending = [match.uuid.uuidString]
            while let key = pending.popLast() {
                guard found.insert(key).inserted else { continue }
                pending.append(contentsOf: links[key] ?? [])
            }
            return found
        }
    }

    private func library() throws -> Library {
        adoptDestination()
        var contents = try storage.load()
        if !contents.health.unconfirmed.isEmpty {
            contents.health.unconfirmed.removeAll(where: BuiltinVoices.shared.contains)
        }
        return Library(contents: contents)
    }

    func health() throws -> VoiceVaultHealth { try Self.lock.withLock { try library().health } }

    func list() throws -> [VoiceRecord] {
        try Self.lock.withLock {
            let library = try library()
            return library.voices.map { m in
                var missing = damaged(m)
                let evidence = m.evidenceHash.flatMap { asset($0, limit: VoiceManifest.evidenceLimit) }
                if library.health.ledgerLost { missing.append("撤销记录") }
                if library.health.unconfirmed.contains(m.id) { missing.append("授权确认") }
                return m.record(evidence: evidence ?? Data(), revokedAt: library.revokedAt(m), missing: missing)
            }
        }
    }

    /// 渲染每句都会调用：只读参考音，原件和证明没变过就不重读。
    func reference(for id: String) throws -> VoiceReference {
        try Self.lock.withLock {
            let manifest = try usable(id)
            guard let pcm = asset(manifest.pcmHash, limit: VoiceManifest.pcmLimit) else { throw VoiceVaultError.missing }
            return VoiceReference(pcm: pcm, transcript: manifest.transcript)
        }
    }

    /// 只确认仍获授权且材料齐全，不读出参考音。合成返回后用它再核对一次。
    func checkUsable(_ id: String) throws {
        try Self.lock.withLock { _ = try usable(id) }
    }

    private func usable(_ id: String) throws -> VoiceManifest {
        let manifest = try library().active(id)
        guard damaged(manifest).isEmpty else { throw VoiceVaultError.missing }
        return manifest
    }

    private func damaged(_ m: VoiceManifest) -> [String] {
        var parts = [(m.pcmHash, "参考音频", VoiceManifest.pcmLimit), (m.originalHash, "原件", VoiceManifest.originalLimit)]
        if let hash = m.evidenceHash { parts.append((hash, "同意证明", VoiceManifest.evidenceLimit)) }
        return parts.filter { !storage.isIntact($0.0, limit: $0.2) }.map(\.1)
    }

    private func asset(_ hash: String, limit: Int) -> Data? {
        guard let data = try? VoiceVaultStorage.read(storage.root.appendingPathComponent(hash), limit: limit),
              VoiceManifest.hash(data) == hash else { return nil }
        return data
    }

    /// 预听和保存走同一检查，不能用草稿绕开撤销。
    func validateDraft(original: Data, pcm: Data, consent: VoiceConsent) throws {
        try Self.lock.withLock {
            _ = try draft(original: original, pcm: pcm, consent: consent, library: library())
        }
    }

    private func draft(original: Data, pcm: Data, consent: VoiceConsent, library: Library) throws
        -> (assets: VoiceAssets, pcmHash: String, originalHash: String) {
        let assets = VoiceAssets(pcm: pcm, original: original, evidence: consent.evidence)
        try assets.validate()
        try VoiceDeclaration(consent).validate(hasEvidence: !assets.evidence.isEmpty)
        try library.requireLedger()
        let pcmHash = VoiceManifest.hash(pcm)
        let originalHash = VoiceManifest.hash(original)
        guard library.revoked[pcmHash] == nil, library.revoked[originalHash] == nil else { throw VoiceVaultError.revoked }
        return (assets, pcmHash, originalHash)
    }

    @discardableResult
    func save(name: String, language: String, source: String, original: Data, pcm: Data, transcript: String,
              consent: VoiceConsent, replacing: String? = nil) throws -> VoiceRecord {
        try Self.lock.withLock {
            let library = try library()
            let draft = try draft(original: original, pcm: pcm, consent: consent, library: library)
            var uuid = UUID()
            var revision = 1
            if let replacing {
                let prior = try library.active(replacing)
                uuid = prior.uuid
                revision = prior.revision + 1
                guard !library.voices.contains(where: { $0.uuid == uuid && $0.revision >= revision })
                else { throw VoiceVaultError.conflict }
            }
            let transcript = transcript.trimmingCharacters(in: .whitespacesAndNewlines)
            let manifest = VoiceManifest(
                uuid: uuid, revision: revision,
                fingerprint: VoiceManifest.fingerprint(pcmHash: draft.pcmHash, transcript: transcript),
                name: name, language: language, source: source,
                createdAt: Int64(Date().timeIntervalSince1970 * 1000),
                pcmHash: draft.pcmHash, originalHash: draft.originalHash,
                evidenceHash: consent.evidence.isEmpty ? nil : VoiceManifest.hash(consent.evidence),
                transcript: transcript, declaration: VoiceDeclaration(consent))
            try manifest.validate()
            return try store(manifest, assets: draft.assets, library: library)
        }
    }

    /// 先永久记下撤销，再按需删除材料；删除中断时许可也不会恢复。
    func revoke(_ id: String, erasing: Bool = false) throws {
        try Self.lock.withLock {
            let current = try library()
            try current.requireLedger()
            guard let match = current.voices.first(where: { $0.id == id }) else { throw VoiceVaultError.missing }
            let library = current.revoking(current.linked(to: match), at: Date())
            try record(library)
            if erasing { try erase(match, from: library) }
        }
    }

    /// 先写撤销记录，再在索引里留一份副本：以后撤销记录被旧备份替换时仍能认出这次撤销。
    /// 没有等待确认的声音后，恢复标记也就完成了使命。
    private func record(_ library: Library) throws {
        try storage.publish(revoked: library.revoked)
        try storage.publish(library.voices, revoked: library.revoked, over: library.health)
        if library.health.unconfirmed.isEmpty { try storage.removeRecheck() }
    }

    /// 撤销记录用备份恢复后，用户确认这个声音（全部版本）仍获授权。已知撤销过的不能靠确认恢复。
    func confirmPermission(_ id: String) throws {
        try Self.lock.withLock {
            let current = try library()
            try current.requireLedger()
            guard let match = current.voices.first(where: { $0.id == id }) else { throw VoiceVaultError.missing }
            guard current.revokedAt(match) == nil else { throw VoiceVaultError.revoked }
            try markConfirmed(match.uuid)
            let library = try library()
            if library.health.unconfirmed.isEmpty { try record(library) }
        }
    }

    private func markConfirmed(_ uuid: UUID) throws {
        guard var mark = try storage.recheck() else { return }
        mark.confirmed.insert(uuid.uuidString)
        try storage.write(mark)
    }

    /// 删除本机保存的原件、参考音、授权材料和索引条目。撤销记录始终保留。
    /// 已撤销的连同关联声音一起删；未撤销的只删这个声音的全部版本。
    func erase(_ id: String) throws {
        try Self.lock.withLock {
            let library = try library()
            guard let match = library.voices.first(where: { $0.id == id }) else { throw VoiceVaultError.missing }
            try erase(match, from: library)
        }
    }

    private func erase(_ match: VoiceManifest, from library: Library) throws {
        let group = library.revokedAt(match) == nil ? [match.uuid.uuidString] : library.linked(to: match)
        let targets = library.voices.filter { group.contains($0.uuid.uuidString) }
        let rest = library.voices.filter { !group.contains($0.uuid.uuidString) }
        // 别的声音还在用的文件留下。先删文件再改索引：中断后条目仍在，可以再删一次。
        try storage.remove(Set(targets.flatMap(\.digests)).subtracting(rest.flatMap(\.digests)))
        // 传空状态：不再为即将删除的内容留损坏副本。
        try storage.publish(rest, revoked: library.revoked, over: VoiceVaultHealth())
    }

    /// 写入内容确定的内置声音，整批只发布一次索引。已有的条目原样保留，只补回缺失的文件。
    /// 音频与用户撤销过的声音相同的不装，返回它们的编号。
    func add(_ items: [(manifest: VoiceManifest, assets: VoiceAssets)]) throws -> Set<String> {
        guard !items.isEmpty else { return [] }
        return try Self.lock.withLock {
            let library = try library()
            try library.requireLedger()
            try storage.createDirectory()
            if library.voices.isEmpty || !library.contents.ledgerComplete { try storage.publish(revoked: library.revoked) }
            var fresh: [VoiceManifest] = [], refused = Set<String>()
            for (manifest, assets) in items {
                guard library.revokedAt(manifest) == nil else {
                    refused.insert(manifest.id)
                    continue
                }
                try assets.validate()
                try VoiceVaultStorage.writePrivate(assets.original, to: storage.root.appendingPathComponent(manifest.originalHash))
                try VoiceVaultStorage.writePrivate(assets.pcm, to: storage.root.appendingPathComponent(manifest.pcmHash))
                if !(library.voices + fresh).contains(where: { $0.id == manifest.id }) { fresh.append(manifest) }
            }
            if !fresh.isEmpty {
                try storage.publish(library.voices + fresh, revoked: library.revoked, over: library.health)
            }
            return refused
        }
    }

    /// 删除内置声音的文件和条目，不留撤销记录，以后可以再下载。
    func uninstall(_ ids: Set<String>) throws {
        try Self.lock.withLock {
            let library = try library()
            let targets = library.voices.filter { ids.contains($0.id) }
            guard !targets.isEmpty else { return }
            let rest = library.voices.filter { !ids.contains($0.id) }
            try storage.remove(Set(targets.flatMap(\.digests)).subtracting(rest.flatMap(\.digests)),
                               keepsDamagedIndex: true)
            try storage.publish(rest, revoked: library.revoked, over: library.health)
        }
    }

    /// 索引丢失后留下的录音和材料不再属于任何声音，由用户确认后清掉。
    func eraseUnlisted() throws {
        try Self.lock.withLock {
            let library = try library()
            try storage.remove(storage.assetNames().subtracting(library.voices.flatMap(\.digests)))
            if library.health.recovered || library.health.dropped > 0 {
                try storage.publish(library.voices, revoked: library.revoked, over: VoiceVaultHealth())
            }
        }
    }

    /// 撤销记录读不出时的恢复：无法得知哪些声音撤销过，所以把库里现有的全部视为已撤销，
    /// 再并入残留记录里还能认出的编号，之后才允许保存新的声音。
    func rebuildRevocations() throws {
        try Self.lock.withLock {
            let library = try library()
            guard library.health.ledgerLost else { return }
            // 残留记录里认得出的编号已经并在 library.revoked 里。
            let keys = try storage.assetNames()
                .union(library.voices.flatMap { [$0.uuid.uuidString, $0.pcmHash, $0.originalHash] })
                .subtracting(BuiltinVoices.shared.keys)
            try record(library.revoking(keys, at: Date()))
        }
    }

    private func store(_ manifest: VoiceManifest, assets: VoiceAssets, library: Library) throws -> VoiceRecord {
        try library.requireLedger()
        guard library.revokedAt(manifest) == nil else { throw VoiceVaultError.revoked }
        let existing = library.voices.first { $0.uuid == manifest.uuid && $0.revision == manifest.revision }
        if let existing, existing != manifest { throw VoiceVaultError.conflict }
        try storage.createDirectory()
        // 先写撤销记录和不可变的内容，再原子发布索引。首次写入中断时仍能打开空库。
        if library.voices.isEmpty || !library.contents.ledgerComplete { try storage.publish(revoked: library.revoked) }
        let write = { try VoiceVaultStorage.writePrivate($0, to: self.storage.root.appendingPathComponent($1)) }
        try write(assets.original, manifest.originalHash)
        try write(assets.pcm, manifest.pcmHash)
        if let hash = manifest.evidenceHash { try write(assets.evidence, hash) }
        // 录入和导入时已经核对过授权，不必再确认一次。
        try markConfirmed(manifest.uuid)
        if existing == nil {
            try storage.publish(library.voices + [manifest], revoked: library.revoked, over: library.health)
        }
        return manifest.record(evidence: assets.evidence)
    }
}

// MARK: 声音包分享与重连

extension VoiceVault {
    func exportVoice(_ id: String, to url: URL) throws {
        try Self.lock.withLock {
            guard url.isFileURL, url.pathExtension.lowercased() == "awvoice" else { throw VoiceVaultError.archive }
            let manifest = try usable(id)
            let assets = VoiceAssets(
                pcm: asset(manifest.pcmHash, limit: VoiceManifest.pcmLimit) ?? Data(),
                original: asset(manifest.originalHash, limit: VoiceManifest.originalLimit) ?? Data(),
                evidence: manifest.evidenceHash.flatMap { asset($0, limit: VoiceManifest.evidenceLimit) } ?? Data())
            try assets.validate()
            try VoiceVaultStorage.writePrivate(VoiceArchive(manifest: manifest, assets: assets).encode(), to: url)
        }
    }

    func inspect(_ url: URL) throws -> VoiceRecord {
        try Self.lock.withLock {
            let data = try VoiceVaultStorage.read(url, limit: VoiceZIP.limit)
            let archive = try VoiceArchive.decode(data)
            let m = archive.manifest
            let library = try library()
            guard library.revokedAt(m) == nil else { throw VoiceVaultError.revoked }
            try library.requireLedger()
            return m.record(evidence: archive.assets.evidence, archiveDigest: VoiceManifest.hash(data))
        }
    }

    @discardableResult
    func importVoice(_ url: URL, confirming review: VoiceRecord) throws -> VoiceRecord {
        try receive(url, expectedID: nil, review: review)
    }

    @discardableResult
    func relink(_ id: String, from url: URL, confirming review: VoiceRecord) throws -> VoiceRecord {
        try receive(url, expectedID: id, review: review)
    }

    private func receive(_ url: URL, expectedID: String?, review: VoiceRecord) throws -> VoiceRecord {
        try Self.lock.withLock {
            let data = try VoiceVaultStorage.read(url, limit: VoiceZIP.limit)
            let digest = VoiceManifest.hash(data)
            guard review.archiveDigest == digest else { throw VoiceVaultError.review }
            let archive = try VoiceArchive.decode(data)
            let m = archive.manifest
            guard review == m.record(evidence: archive.assets.evidence, archiveDigest: digest),
                  expectedID == nil || expectedID == m.id else { throw VoiceVaultError.conflict }
            let library = try library()
            return try store(m, assets: archive.assets, library: library)
        }
    }
}
