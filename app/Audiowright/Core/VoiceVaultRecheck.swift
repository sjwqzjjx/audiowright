// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import os

/// 撤销记录丢失后留下的标记。恢复的旧备份不含备份之后的撤销，所以在用户逐个确认之前，
/// 声音不能仅凭“记录里没有”就重新可用。
struct VoiceRecheck: Codable, Equatable {
    /// 记录丢失时从其他地方还能认出的撤销，继续有效。
    var known: [String: Date] = [:]
    /// 用户在恢复之后确认过、或恢复之后才录入的声音编号。
    var confirmed: Set<String> = []
}

/// 标记放在声音库目录旁边：用备份整个替换声音库目录时，标记仍然留着。
extension VoiceVaultStorage {
    private static let log = Logger(subsystem: "Audiowright", category: "VoiceVault")
    private static let recheckLimit = 32 * 1024 * 1024

    var recheckURL: URL {
        root.deletingLastPathComponent().appendingPathComponent(root.lastPathComponent + ".recheck.json", isDirectory: false)
    }

    /// 没有标记返回 nil。标记在但已损坏时，按“都没有确认过”处理；
    /// 只是暂时读不出就报错，免得把已确认的和已知的撤销一起覆盖掉。
    func recheck() throws -> VoiceRecheck? {
        var info = stat()
        guard lstat(recheckURL.path, &info) == 0 else { return nil }
        let data: Data
        do { data = try Self.read(recheckURL, limit: Self.recheckLimit) } catch VoiceVaultError.storage {
            throw VoiceVaultError.storage
        } catch { return VoiceRecheck() }
        return (try? JSONDecoder().decode(VoiceRecheck.self, from: data)) ?? VoiceRecheck()
    }

    func write(_ mark: VoiceRecheck) throws {
        try Self.writePrivate(JSONEncoder().encode(mark), to: recheckURL)
    }

    func removeRecheck() throws {
        guard unlink(recheckURL.path) == 0 || errno == ENOENT else { throw VoiceVaultError.storage }
    }

    /// 把标记并入读到的内容：记录仍丢失时写下或更新标记，记录恢复后列出要重新确认的声音。
    func applyRecheck(to contents: Contents) throws -> Contents {
        let mark = try recheck()
        guard contents.health.ledgerLost || mark != nil else { return contents }
        var result = contents
        result.revoked.merge(mark?.known ?? [:]) { min($0, $1) }
        if contents.health.ledgerLost {
            let now = Date()
            for key in residualRevocations() where result.revoked[key] == nil { result.revoked[key] = now }
            let next = VoiceRecheck(known: result.revoked)
            if next != mark { remember(next) }
            return result
        }
        let confirmed = mark?.confirmed ?? []
        result.health.unconfirmed = result.voices
            .filter { result.revokedAt($0) == nil && !confirmed.contains($0.uuid.uuidString) }.map(\.id)
        return result
    }

    /// 写不进去时仍能查看声音库，合成照样被“记录已损坏”拦住。
    private func remember(_ mark: VoiceRecheck) {
        do { try write(mark) } catch {
            Self.log.error("撤销记录丢失的标记写不进去：\(error.localizedDescription, privacy: .public)")
        }
    }
}

extension VoiceVaultStorage.Contents {
    func revokedAt(_ m: VoiceManifest) -> Date? {
        revoked[m.uuid.uuidString] ?? revoked[m.pcmHash] ?? revoked[m.originalHash]
    }
}
