// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWInference
import XCTest
@testable import Audiowright

final class VoiceVaultTests: XCTestCase {
    private let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    private var vault: VoiceVault { VoiceVault(root: root.appendingPathComponent("声音库")) }
    private var archive: URL { root.appendingPathComponent("分享.awvoice") }
    private let pcm = Data(repeating: 0x3e, count: 2_400 * 4)
    private let original = Data("原始录音".utf8)
    private let permission = VoiceConsent.authorized(owner: "李", license: "仅限本书", proof: Data("证明".utf8))

    override func tearDownWithError() throws {
        if FileManager.default.fileExists(atPath: root.path) {
            try FileManager.default.removeItem(at: root)
        }
    }

    @discardableResult
    private func save(_ text: String = "早上好", replacing: String? = nil) throws -> VoiceRecord {
        try vault.save(name: "旁白", language: "zh", source: "录音.wav", original: original,
                       pcm: pcm, transcript: text, consent: permission, replacing: replacing)
    }

    func testReopenPreservesBothImmutableRevisionsAndBindsTranscriptAndPCM() throws {
        let first = try save()
        let second = try save("晚上好", replacing: first.id)
        XCTAssertNotNil(first.id.range(of: #"^clone:[a-f0-9-]{36}:1:[a-f0-9]{64}$"#, options: .regularExpression))
        XCTAssertEqual(second.revision, 2)
        XCTAssertEqual(first.id.split(separator: ":")[1], second.id.split(separator: ":")[1])
        XCTAssertNotEqual(first.fingerprint, second.fingerprint)
        let other = try vault.save(name: "旁白", language: "zh", source: "录音.wav", original: original,
                                   pcm: Data(pcm.prefix(1_920 * 4)), transcript: first.transcript, consent: permission)
        XCTAssertNotEqual(first.fingerprint, other.fingerprint)
        XCTAssertEqual(try vault.reference(for: first.id).pcm, pcm)
        XCTAssertEqual(try vault.reference(for: second.id).transcript, "晚上好")
        XCTAssertEqual(try vault.list().count, 3)
        XCTAssertThrowsError(try save("过期", replacing: first.id))
        XCTAssertThrowsError(try vault.reference(for: second.id.replacingOccurrences(of: ":2:", with: ":1:")))
    }

    func testRevocationSurvivesRestartAndBlocksReimportRelinkReplacementAndAudioAliases() throws {
        let first = try save()
        let latest = try save("改稿", replacing: first.id)
        let alias = try save("另一份")
        try vault.exportVoice(first.id, to: archive)
        let inspected = try vault.inspect(archive)
        let existing = vault
        try vault.revoke(latest.id)
        for item in [first, latest, alias] {
            XCTAssertThrowsError(try existing.reference(for: item.id))
            XCTAssertThrowsError(try existing.exportVoice(item.id, to: archive))
        }
        XCTAssertThrowsError(try vault.importVoice(archive, confirming: inspected))
        XCTAssertThrowsError(try vault.relink(first.id, from: archive, confirming: inspected))
        XCTAssertThrowsError(try save("再改稿", replacing: latest.id))
        XCTAssertThrowsError(try save("再录入"))
        XCTAssertThrowsError(try vault.save(name: "改名", language: "zh", source: "别名", original: Data([1]),
                                            pcm: pcm, transcript: "改稿", consent: permission))
        XCTAssertTrue(try vault.list().allSatisfy { !$0.isUsable && $0.revokedAt != nil })
    }

    func testRejectsMissingEvidenceMalformedSamplesAndFalseConsent() throws {
        let statement = VoiceVault.makeStatement()
        for consent in [
            VoiceConsent.authorized(owner: " ", license: "已同意", proof: Data([1])),
            .authorized(owner: "某人", license: "", proof: Data([1])),
            .authorized(owner: "某人", license: "已同意", proof: Data()),
            .recorded(statement: statement, recognized: "不同意" + statement, recording: Data([1])),
            .recorded(statement: "1234", recognized: "1234", recording: Data([1])),
            .recorded(statement: statement, recognized: statement, recording: Data()),
            .designed(prompt: " ", model: "模型")
        ] {
            XCTAssertThrowsError(try vault.save(name: "声音", language: "zh", source: "录音", original: original,
                                                pcm: pcm, transcript: "文字", consent: consent))
        }
        for invalid in [Data(), Data([0]), pcm + Data([0, 0, 192, 127]), pcm + Data([0, 0, 128, 127])] {
            XCTAssertThrowsError(try vault.save(name: "声音", language: "zh", source: "录音", original: original,
                                                pcm: invalid, transcript: "文字", consent: permission))
        }
        XCTAssertThrowsError(try save(" \n"))
        XCTAssertTrue(try vault.list().isEmpty)
    }

    func testDraftUsesSharedChallengeAndChecksOriginalAndCleanedAudioAfterRevocation() throws {
        let statement = VoiceVault.makeStatement()
        let code = String(statement.suffix(6))
        XCTAssertEqual(statement, VoiceChallenge.statement + code)
        XCTAssertTrue(VoiceChallenge.matches(statement, code: code))
        let consent = VoiceConsent.recorded(statement: statement, recognized: statement, recording: Data([1]))
        try vault.validateDraft(original: original, pcm: pcm, consent: consent)
        XCTAssertThrowsError(try vault.validateDraft(original: original, pcm: pcm, consent:
            .recorded(statement: statement, recognized: "不" + statement, recording: Data([1]))))
        try vault.revoke(save().id)
        XCTAssertThrowsError(try vault.validateDraft(original: original, pcm: Data(pcm.prefix(1_920 * 4)), consent: consent))
        XCTAssertThrowsError(try vault.validateDraft(original: Data([1]), pcm: pcm, consent: consent))
    }

    func testMatchesInferenceLimitsForFramesAndCharacters() throws {
        let maximum = Data(repeating: 0x3e, count: 24_000 * 30 * 4)
        let text = String(repeating: "字", count: 2000)
        XCTAssertNoThrow(try vault.save(name: "声音", language: "zh", source: "录音", original: original,
                                        pcm: maximum, transcript: text, consent: permission))
        XCTAssertThrowsError(try save(text + "字"))
        XCTAssertThrowsError(try vault.validateDraft(original: original, pcm: maximum + Data(count: 4), consent: permission))
        XCTAssertThrowsError(try vault.validateDraft(original: original, pcm: Data(count: 1_919 * 4), consent: permission))
    }

    func testImportRequiresReviewOfExactlyThisArchiveAndPreservesConsent() throws {
        let first = try save()
        let second = try save("另外一份")
        let target = VoiceVault(root: root.appendingPathComponent("导入"))
        try vault.exportVoice(first.id, to: archive)
        let reviewed = try target.inspect(archive)
        XCTAssertTrue(try target.list().isEmpty)
        XCTAssertEqual(reviewed.consent, permission)
        try vault.exportVoice(second.id, to: archive)
        XCTAssertThrowsError(try target.importVoice(archive, confirming: reviewed))
        XCTAssertTrue(try target.list().isEmpty)
        try vault.exportVoice(first.id, to: archive)
        XCTAssertEqual(try target.importVoice(archive, confirming: reviewed).id, first.id)
        XCTAssertEqual(try target.reference(for: first.id).pcm, pcm)
        XCTAssertEqual(try target.list().first?.consent, permission)
    }

    func testMissingOrLinkedMaterialBlocksUseAndRelinkRequiresExactRecord() throws {
        let first = try save()
        let other = try save("其他版本")
        try vault.exportVoice(first.id, to: archive)
        let reviewed = try vault.inspect(archive)
        let directory = root.appendingPathComponent("声音库")
        let files = try FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: nil)
        let proof = try XCTUnwrap(files.first { (try? Data(contentsOf: $0)) == permission.evidence })
        let outside = root.appendingPathComponent("外部证明")
        try FileManager.default.moveItem(at: proof, to: outside)
        XCTAssertEqual(try vault.list().first?.missing, ["同意证明"])
        XCTAssertThrowsError(try vault.reference(for: first.id))
        try FileManager.default.createSymbolicLink(at: proof, withDestinationURL: outside)
        XCTAssertThrowsError(try vault.reference(for: first.id))
        XCTAssertThrowsError(try vault.exportVoice(first.id, to: archive))
        XCTAssertThrowsError(try vault.relink(other.id, from: archive, confirming: reviewed))
        XCTAssertTrue(try vault.relink(first.id, from: archive, confirming: reviewed).isUsable)
        XCTAssertEqual(try vault.reference(for: first.id).pcm, pcm)
        XCTAssertEqual(try vault.list().count, 2)
        XCTAssertEqual(try Data(contentsOf: outside), permission.evidence)
        let raw = try XCTUnwrap(files.first { (try? Data(contentsOf: $0)) == original })
        try Data([0]).write(to: raw)
        XCTAssertEqual(try vault.list().first?.missing, ["原件"])
        XCTAssertThrowsError(try vault.reference(for: first.id))
        try vault.relink(first.id, from: archive, confirming: reviewed)
        XCTAssertEqual(try Data(contentsOf: raw), original)
    }

    func testPersonalAndDesignedArchiveRoundTrips() throws {
        let statement = VoiceVault.makeStatement()
        for permission in [
            VoiceConsent.recorded(statement: statement, recognized: statement, recording: Data("声明录音".utf8)),
            .designed(prompt: "温暖的旁白", model: "模型 v1")
        ] {
            let item = try vault.save(name: "角色", language: "zh", source: "本机", original: original,
                                      pcm: pcm, transcript: "你好", consent: permission)
            try vault.exportVoice(item.id, to: archive)
            let target = VoiceVault(root: root.appendingPathComponent(UUID().uuidString))
            let reviewed = try target.inspect(archive)
            XCTAssertEqual(reviewed.consent, permission)
            XCTAssertEqual(try target.importVoice(archive, confirming: reviewed), item)
            XCTAssertEqual(try target.list(), [item])
        }
    }

    func testRejectsTraversalCorruptDataDuplicateDirectoryAndBogusSizes() throws {
        let item = try save()
        try vault.exportVoice(item.id, to: archive)
        let bytes = try Data(contentsOf: archive)
        XCTAssertEqual(bytes.prefix(4), Data([0x50, 0x4b, 3, 4]))
        let target = VoiceVault(root: root.appendingPathComponent("目标"))
        let reviewed = try target.inspect(archive)
        var traversal = bytes
        traversal.replaceSubrange(30..<33, with: "../".utf8)
        var oversized = bytes
        oversized.replaceSubrange(18..<26, with: Data(repeating: 255, count: 8))
        var compressed = bytes
        compressed[8] = 8
        var corrupt = bytes
        let proof = try XCTUnwrap(bytes.range(of: permission.evidence))
        corrupt[proof.lowerBound] ^= 1
        var mismatch = bytes
        let central = try XCTUnwrap(bytes.range(of: Data([0x50, 0x4b, 1, 2])))
        mismatch[central.lowerBound + 46] ^= 1
        for invalid in [traversal, oversized, compressed, corrupt, mismatch, bytes + bytes,
                        Data(bytes.prefix(29)), Data(bytes.dropLast()), Data()] {
            try invalid.write(to: archive)
            XCTAssertThrowsError(try target.inspect(archive))
            XCTAssertThrowsError(try target.importVoice(archive, confirming: reviewed))
        }
        XCTAssertTrue(try target.list().isEmpty)
    }

    func testRestoringAnOldCatalogCannotRestorePermission() throws {
        let first = try save()
        let catalog = root.appendingPathComponent("声音库/index.json")
        let old = try Data(contentsOf: catalog)
        let changed = Data(repeating: 0x3f, count: pcm.count)
        let next = try vault.save(name: "第二版", language: "zh", source: "新样音", original: changed,
                                  pcm: changed, transcript: "第二版", consent: permission, replacing: first.id)
        try vault.exportVoice(next.id, to: archive)
        let review = try vault.inspect(archive)
        try vault.revoke(next.id)
        try old.write(to: catalog, options: .atomic)
        XCTAssertThrowsError(try vault.reference(for: first.id))
        XCTAssertThrowsError(try vault.validateDraft(original: changed, pcm: changed, consent: permission))
        XCTAssertThrowsError(try vault.importVoice(archive, confirming: review))
    }

    func testValidZipCRCIsInsufficientForConsentTranscriptEvidenceAndAudio() throws {
        let item = try save()
        try vault.exportVoice(item.id, to: archive)
        let files = try VoiceZIP.decode(Data(contentsOf: archive))
        for index in files.indices {
            var swapped = files.map { Data($0) }
            swapped[index][0] ^= 1
            try VoiceZIP.encode(swapped).write(to: archive)
            XCTAssertThrowsError(try vault.inspect(archive))
        }
    }

    func testRelinkRefusesChangedLicenseEvenWhenSameIDAndNewArchiveReviewed() throws {
        let item = try save()
        try vault.exportVoice(item.id, to: archive)
        let package = try VoiceArchive.decode(Data(contentsOf: archive))
        let json = try JSONEncoder().encode(package.manifest)
        let edited = String(decoding: json, as: UTF8.self).replacingOccurrences(of: "仅限本书", with: "全部用途")
        let modified = try JSONDecoder().decode(VoiceManifest.self, from: Data(edited.utf8))
        try VoiceArchive(manifest: modified, assets: package.assets).encode().write(to: archive)
        let review = try vault.inspect(archive)
        XCTAssertEqual(review.id, item.id)
        XCTAssertThrowsError(try vault.relink(item.id, from: archive, confirming: review))
        XCTAssertThrowsError(try vault.importVoice(archive, confirming: review))
        XCTAssertEqual(try vault.list(), [item])
    }

    func testConcurrentInstancesDoNotLoseSavesOrExposeRevokedAudio() throws {
        let location = root.appendingPathComponent("声音库")
        let pcm = pcm, original = original, permission = permission
        DispatchQueue.concurrentPerform(iterations: 12) { i in
            let writer = VoiceVault(root: location)
            do {
                try writer.save(name: "声音", language: "zh", source: "录音", original: original,
                                pcm: pcm, transcript: "第\(i)份", consent: permission)
            } catch {
                XCTFail("保存失败：\(error)")
            }
        }
        let ids = try vault.list().map(\.id)
        XCTAssertEqual(Set(ids).count, 12)
        try vault.revoke(XCTUnwrap(ids.first))
        DispatchQueue.concurrentPerform(iterations: ids.count) { i in
            let reader = VoiceVault(root: location)
            XCTAssertNil(try? reader.reference(for: ids[i]))
        }
    }

    func testRevocationLedgerCannotBeSilentlyResetOrRemoved() throws {
        let first = try save()
        try vault.exportVoice(first.id, to: archive)
        let review = try vault.inspect(archive)
        try vault.revoke(first.id)
        let file = root.appendingPathComponent("声音库/revocations.json")
        try Data("{}".utf8).write(to: file)
        XCTAssertThrowsError(try vault.reference(for: first.id))
        XCTAssertThrowsError(try vault.importVoice(archive, confirming: review))
        try FileManager.default.removeItem(at: file)
        XCTAssertThrowsError(try vault.validateDraft(original: original, pcm: pcm, consent: permission))
        XCTAssertThrowsError(try save())
    }

    // MARK: 索引损坏与恢复

    private func file(_ name: String) -> URL { root.appendingPathComponent("声音库").appendingPathComponent(name) }

    func testTruncatedIndexDoesNotDisableOtherVoices() throws {
        let first = try save()
        let second = try save("第二份")
        let data = try Data(contentsOf: file("index.json"))
        try Data(data.prefix(data.count / 2)).write(to: file("index.json"))
        XCTAssertEqual(Set(try vault.list().map(\.id)), [first.id, second.id])
        XCTAssertEqual(try vault.reference(for: first.id).pcm, pcm)
        let third = try save("第三份")
        XCTAssertEqual(try vault.list().count, 3)
        XCTAssertTrue(try vault.list().contains(third))
    }

    func testFirstSaveInterruptedBetweenIndexesStillOpens() throws {
        let item = try save()
        // 首次写入时只来得及发布撤销记录
        for name in try FileManager.default.contentsOfDirectory(atPath: file("").path) where !name.hasPrefix("revocations") {
            try FileManager.default.removeItem(at: file(name))
        }
        XCTAssertTrue(try vault.list().isEmpty)
        XCTAssertNotEqual(try save().id, item.id)
    }

    func testOneBadEntryIsSkippedAndReported() throws {
        let first = try save()
        _ = try save("第二份")
        // 正本和备份都坏：逐条抢救
        for name in ["index.json", "index.backup.json"] {
            var json = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: file(name))) as? [String: Any])
            var items = try XCTUnwrap(json["value"] as? [[String: Any]])
            items[1]["fingerprint"] = "坏"
            json["value"] = items
            try JSONSerialization.data(withJSONObject: json).write(to: file(name))
        }
        XCTAssertEqual(try vault.list().map(\.id), [first.id])
        XCTAssertEqual(try vault.health(), VoiceVaultHealth(recovered: true, dropped: 1))
        XCTAssertNoThrow(try vault.reference(for: first.id))
        try save("第三份")
        XCTAssertEqual(try vault.health(), VoiceVaultHealth())
        XCTAssertTrue(FileManager.default.fileExists(atPath: file("index.damaged.json").path))
    }

    func testBothIndexesUnreadableLeavesUsableLibraryAndClearableFiles() throws {
        let item = try save()
        for name in ["index.json", "index.backup.json"] { try Data("坏".utf8).write(to: file(name)) }
        XCTAssertTrue(try vault.list().isEmpty)
        XCTAssertEqual(try vault.health().unlisted, 3)
        try vault.eraseUnlisted()
        XCTAssertEqual(try vault.health(), VoiceVaultHealth())
        XCTAssertNotEqual(try save().id, item.id)
    }

    func testNewerIndexVersionIsNeverOverwritten() throws {
        try save()
        let data = Data(#"{"version":2,"checksum":"","value":[]}"#.utf8)
        try data.write(to: file("index.json"))
        XCTAssertThrowsError(try vault.list())
        XCTAssertThrowsError(try save("第二份"))
        XCTAssertEqual(try Data(contentsOf: file("index.json")), data)
    }

    func testDamagedLedgerUsesBackupAndLostLedgerRefusesEverythingUntilRebuilt() throws {
        let revoked = try save()
        let other = Data(repeating: 0x3f, count: pcm.count)
        let kept = try vault.save(name: "另一个", language: "zh", source: "样音", original: other, pcm: other,
                                  transcript: "另一个", consent: permission)
        try vault.exportVoice(revoked.id, to: archive)
        let review = try vault.inspect(archive)
        try vault.revoke(revoked.id)
        try Data("坏".utf8).write(to: file("revocations.json"))
        // 备份还在：撤销的仍停用，其他声音照常
        XCTAssertThrowsError(try vault.reference(for: revoked.id))
        XCTAssertNoThrow(try vault.reference(for: kept.id))
        XCTAssertThrowsError(try vault.importVoice(archive, confirming: review))
        // 下次保存补齐正本，再坏掉备份也不丢撤销
        try vault.save(name: "第三个", language: "zh", source: "样音", original: other, pcm: other,
                       transcript: "第三个", consent: permission)
        try Data("坏".utf8).write(to: file("revocations.backup.json"))
        XCTAssertNoThrow(try vault.reference(for: kept.id))
        XCTAssertThrowsError(try vault.reference(for: revoked.id))

        try Data("坏".utf8).write(to: file("revocations.json"))
        XCTAssertTrue(try vault.health().ledgerLost)
        XCTAssertTrue(try vault.list().allSatisfy { !$0.isUsable })
        for id in [revoked.id, kept.id] {
            XCTAssertThrowsError(try vault.reference(for: id))
            XCTAssertThrowsError(try vault.checkUsable(id))
        }
        XCTAssertThrowsError(try save("新的"))
        XCTAssertThrowsError(try vault.importVoice(archive, confirming: review))

        try vault.rebuildRevocations()
        XCTAssertFalse(try vault.health().ledgerLost)
        XCTAssertTrue(try vault.list().allSatisfy { $0.revokedAt != nil })
        XCTAssertThrowsError(try vault.importVoice(archive, confirming: review))
        let fresh = Data(repeating: 0x3d, count: pcm.count)
        XCTAssertNoThrow(try vault.save(name: "新声音", language: "zh", source: "样音", original: fresh, pcm: fresh,
                                        transcript: "新", consent: permission))
    }

    /// 两份撤销记录都坏，用户恢复了撤销之前的旧备份：之后撤销的声音不能重新可用。
    func testRestoringAnOldLedgerDoesNotReviveLaterRevocations() throws {
        let first = try save()
        let old = try Data(contentsOf: file("revocations.json"))
        try vault.exportVoice(first.id, to: archive)
        let review = try vault.inspect(archive)
        try vault.revoke(first.id)
        for name in ["revocations.json", "revocations.backup.json"] { try Data("坏".utf8).write(to: file(name)) }
        XCTAssertThrowsError(try vault.reference(for: first.id))
        try old.write(to: file("revocations.json"))
        XCTAssertThrowsError(try vault.reference(for: first.id))
        XCTAssertThrowsError(try vault.checkUsable(first.id))
        XCTAssertThrowsError(try vault.importVoice(archive, confirming: review))
        XCTAssertFalse(try XCTUnwrap(vault.list().first).isUsable)
    }

    /// 权限、磁盘出错等造成的一次读不出不是损坏：先报错，恢复后照常可用，不必重新确认授权。
    func testTemporarilyUnreadableFilesAreNotTreatedAsLost() throws {
        let item = try save()
        for names in [ledgers, ["index.json", "index.backup.json"]] {
            for name in names { XCTAssertEqual(chmod(file(name).path, 0), 0) }
            XCTAssertThrowsError(try vault.health()) {
                guard case VoiceVaultError.storage = $0 else { return XCTFail("\($0)") }
            }
            XCTAssertThrowsError(try vault.reference(for: item.id))
            XCTAssertThrowsError(try saveOther())
            for name in names { XCTAssertEqual(chmod(file(name).path, 0o600), 0) }
            XCTAssertFalse(FileManager.default.fileExists(atPath: recheckMark.path))
            XCTAssertEqual(try vault.health(), VoiceVaultHealth())
            XCTAssertNoThrow(try vault.reference(for: item.id))
        }
        // 只有一份读不出时，用另一份照常工作
        XCTAssertEqual(chmod(file(ledgers[0]).path, 0), 0)
        XCTAssertNoThrow(try vault.reference(for: item.id))
    }

    /// 标记暂时读不出时不能重写它，否则已知的撤销会丢。
    func testTemporarilyUnreadableRecheckMarkIsKept() throws {
        let item = try save()
        try storageMark()
        let before = try Data(contentsOf: recheckMark)
        XCTAssertEqual(chmod(recheckMark.path, 0), 0)
        XCTAssertThrowsError(try vault.confirmPermission(item.id))
        XCTAssertEqual(chmod(recheckMark.path, 0o600), 0)
        XCTAssertEqual(try Data(contentsOf: recheckMark), before)
    }

    private func storageMark() throws {
        try JSONEncoder().encode(VoiceRecheck(known: ["x": Date()])).write(to: recheckMark)
    }

    private let ledgers = ["revocations.json", "revocations.backup.json"]
    private var recheckMark: URL { root.appendingPathComponent("声音库.recheck.json") }

    private func breakLedgers() throws {
        for name in ledgers { try Data("坏".utf8).write(to: file(name)) }
        XCTAssertTrue(try vault.health().ledgerLost)
    }

    /// 去掉索引里的撤销副本，相当于旧版本写的索引。
    private func dropRevokedCopies() throws {
        for name in ["index.json", "index.backup.json"] {
            var object = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: file(name))) as? [String: Any])
            object["revoked"] = nil
            try JSONSerialization.data(withJSONObject: object).write(to: file(name))
        }
    }

    private func saveOther(_ byte: UInt8 = 0x3f) throws -> VoiceRecord {
        let data = Data(repeating: byte, count: pcm.count)
        return try vault.save(name: "另一个", language: "zh", source: "样音", original: data, pcm: data,
                              transcript: "无关", consent: permission)
    }

    /// 旧版索引没有撤销副本，认不出备份之后撤销过谁：逐个确认之前都不可用。
    func testRestoredLedgerListsVoicesForConfirmationOneByOne() throws {
        let first = try save(), other = try saveOther()
        let old = try Data(contentsOf: file("revocations.json"))
        try vault.revoke(first.id)
        try dropRevokedCopies()
        try breakLedgers()
        for name in ledgers { try old.write(to: file(name)) }
        XCTAssertEqual(Set(try vault.health().unconfirmed), [first.id, other.id])
        XCTAssertTrue(try vault.list().allSatisfy { !$0.isUsable && $0.missing == ["授权确认"] })
        XCTAssertThrowsError(try vault.checkUsable(other.id)) {
            guard case VoiceVaultError.unconfirmed = $0 else { return XCTFail("\($0)") }
        }
        try vault.confirmPermission(other.id)
        XCTAssertNoThrow(try vault.reference(for: other.id))
        XCTAssertThrowsError(try vault.reference(for: first.id))
        // 恢复之后录入的声音不必再确认
        let fresh = try saveOther(0x3d)
        XCTAssertNoThrow(try vault.reference(for: fresh.id))
        XCTAssertEqual(try vault.health().unconfirmed, [first.id])
        try vault.revoke(first.id)
        XCTAssertEqual(try vault.health().unconfirmed, [])
        XCTAssertFalse(FileManager.default.fileExists(atPath: recheckMark.path))
        XCTAssertNoThrow(try vault.reference(for: other.id))
        XCTAssertThrowsError(try vault.confirmPermission(first.id))
    }

    /// 整个目录换回旧备份时，索引里的副本也旧了，靠目录外的标记识别。
    func testRestoringTheWholeDirectoryKeepsKnownRevocations() throws {
        let first = try save(), other = try saveOther()
        let backup = root.appendingPathComponent("备份")
        try FileManager.default.copyItem(at: file(""), to: backup)
        try vault.revoke(first.id)
        try breakLedgers()
        try FileManager.default.removeItem(at: file(""))
        try FileManager.default.copyItem(at: backup, to: file(""))
        XCTAssertNotNil(try vault.list().first { $0.id == first.id }?.revokedAt)
        XCTAssertThrowsError(try vault.confirmPermission(first.id))
        XCTAssertEqual(try vault.health().unconfirmed, [other.id])
        try vault.confirmPermission(other.id)
        // 标记清掉之后，已知的撤销已经写回记录
        XCTAssertFalse(FileManager.default.fileExists(atPath: recheckMark.path))
        XCTAssertThrowsError(try vault.reference(for: first.id))
        XCTAssertNoThrow(try vault.reference(for: other.id))
    }

    func testUnreadableRecheckMarkTreatsEverythingAsUnconfirmed() throws {
        let item = try save()
        try Data("坏".utf8).write(to: recheckMark)
        XCTAssertThrowsError(try vault.reference(for: item.id))
        try vault.confirmPermission(item.id)
        XCTAssertNoThrow(try vault.reference(for: item.id))
    }

    func testRevocationIsTheUnionOfBothLedgers() throws {
        let first = try save(), other = try saveOther()
        let empty = try Data(contentsOf: file("revocations.json"))
        try vault.revoke(first.id)
        let onlyFirst = try Data(contentsOf: file("revocations.json"))
        for name in ledgers { try empty.write(to: file(name)) }
        try dropRevokedCopies()
        XCTAssertNoThrow(try vault.reference(for: first.id))
        try vault.revoke(other.id)
        try dropRevokedCopies()
        let onlyOther = try Data(contentsOf: file("revocations.json"))
        for pair in [(onlyFirst, onlyOther), (onlyOther, onlyFirst)] {
            try pair.0.write(to: file(ledgers[0]))
            try pair.1.write(to: file(ledgers[1]))
            for item in [first, other] { XCTAssertThrowsError(try vault.reference(for: item.id)) }
        }
    }

    /// 重建前声音已从库里删掉，只有残留的坏记录里还有它的编号。
    func testRebuildKeepsRevocationsReadableInDamagedLedger() throws {
        let first = try save()
        try vault.exportVoice(first.id, to: archive)
        let review = try vault.inspect(archive)
        try vault.revoke(first.id, erasing: true)
        try dropRevokedCopies()
        for name in ledgers { try Data(contentsOf: file(name)).dropLast(1).write(to: file(name)) }
        XCTAssertTrue(try vault.health().ledgerLost)
        // 目录外的标记也认得它，这里只看重建本身
        try vault.rebuildRevocations()
        XCTAssertFalse(try vault.health().ledgerLost)
        XCTAssertFalse(FileManager.default.fileExists(atPath: recheckMark.path))
        XCTAssertThrowsError(try vault.importVoice(archive, confirming: review))
        XCTAssertThrowsError(try save())
    }

    /// 索引丢失后留下的录音可能属于撤销过的声音，重建后不能再次保存。
    func testRebuildStopsUnlistedMaterial() throws {
        try save()
        for name in ["index.json", "index.backup.json"] + ledgers { try Data("坏".utf8).write(to: file(name)) }
        XCTAssertTrue(try vault.list().isEmpty)
        try vault.rebuildRevocations()
        XCTAssertThrowsError(try save())
        XCTAssertNoThrow(try saveOther())
    }

    func testRebuildDoesNothingWhileLedgerIsReadable() throws {
        let item = try save()
        try vault.rebuildRevocations()
        XCTAssertNoThrow(try vault.reference(for: item.id))
        try Data("坏".utf8).write(to: file(ledgers[0]))
        try vault.rebuildRevocations()
        XCTAssertNoThrow(try vault.reference(for: item.id))
    }

    /// 校验和对得上，但其中一条内容不合法：只跳过这一条。
    func testInvalidEntryInAnIntactIndexIsSkipped() throws {
        let first = try save(), other = try saveOther()
        var object = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(contentsOf: file("index.json"))) as? [String: Any])
        var items = try XCTUnwrap(object["value"] as? [[String: Any]])
        items[0]["name"] = ""
        object["value"] = items
        let value = try JSONSerialization.data(withJSONObject: items, options: [.sortedKeys, .withoutEscapingSlashes])
        object["checksum"] = VoiceManifest.hash(value)
        try JSONSerialization.data(withJSONObject: object).write(to: file("index.json"))
        XCTAssertEqual(try vault.list().map(\.id), [other.id])
        XCTAssertFalse(try vault.health().recovered, "应当走校验通过的路径")
        XCTAssertEqual(try vault.health().dropped, 1)
        XCTAssertNoThrow(try vault.reference(for: other.id))
        XCTAssertThrowsError(try vault.reference(for: first.id))
    }

    // MARK: 删除本机材料

    private func contents() throws -> Data {
        try FileManager.default.contentsOfDirectory(at: file(""), includingPropertiesForKeys: nil)
            .reduce(into: Data()) { $0.append(try Data(contentsOf: $1)) }
    }

    func testRevokeAndEraseRemovesEveryCopyButKeepsRevocation() throws {
        let first = try save("机密文字")
        let alias = try save("另一份机密")
        let other = Data(repeating: 0x3f, count: pcm.count)
        let kept = try vault.save(name: "无关声音", language: "zh", source: "样音", original: other, pcm: other,
                                  transcript: "无关", consent: permission)
        try vault.exportVoice(first.id, to: archive)
        let review = try vault.inspect(archive)
        // 损坏索引的副本和没写完的临时文件也可能含有文字稿或录音
        try Data("机密文字".utf8).write(to: file("index.damaged.json"))
        try original.write(to: file(".残留.tmp"))
        try vault.revoke(first.id, erasing: true)
        XCTAssertEqual(try vault.list().map(\.id), [kept.id])
        let left = try contents()
        for secret in [original, pcm, Data("机密".utf8)] { XCTAssertNil(left.range(of: secret)) }
        // 授权证明与无关声音共用，不能误删
        XCTAssertNoThrow(try vault.reference(for: kept.id))
        for item in [first, alias] { XCTAssertThrowsError(try vault.reference(for: item.id)) }
        XCTAssertThrowsError(try vault.importVoice(archive, confirming: review))
        XCTAssertThrowsError(try save("机密文字"))
    }

    func testRevokeAloneKeepsMaterialsUntilErased() throws {
        let item = try save()
        try vault.revoke(item.id)
        XCTAssertNotNil(try contents().range(of: original))
        XCTAssertNotNil(try vault.list().first?.revokedAt)
        try vault.erase(item.id)
        XCTAssertNil(try contents().range(of: original))
        XCTAssertTrue(try vault.list().isEmpty)
        XCTAssertThrowsError(try save())
    }

    func testEraseWithoutRevokingRemovesAllVersionsAndAllowsReimport() throws {
        let first = try save()
        let second = try save("改稿", replacing: first.id)
        let alias = try save("别名")
        try vault.exportVoice(first.id, to: archive)
        let review = try vault.inspect(archive)
        try vault.erase(second.id)
        XCTAssertEqual(try vault.list().map(\.id), [alias.id])
        XCTAssertNoThrow(try vault.reference(for: alias.id))
        XCTAssertNoThrow(try vault.importVoice(archive, confirming: review))
    }

    /// 核对结果会缓存，但文件一变就要重新核对。
    func testCachedVerificationNoticesInPlaceEdit() throws {
        let item = try save()
        XCTAssertNoThrow(try vault.checkUsable(item.id))
        let raw = file(VoiceManifest.hash(original))
        let handle = try FileHandle(forWritingTo: raw)
        try handle.write(contentsOf: Data([0]))
        try handle.close()
        XCTAssertThrowsError(try vault.checkUsable(item.id))
        XCTAssertThrowsError(try vault.reference(for: item.id))
    }

    func testExportAndReplacementKeepSensitiveFilesPrivate() throws {
        let item = try save()
        for _ in 0..<2 {
            try vault.exportVoice(item.id, to: archive)
            let attributes = try FileManager.default.attributesOfItem(atPath: archive.path)
            XCTAssertEqual(attributes[.posixPermissions] as? Int, 0o600)
        }
    }
}
