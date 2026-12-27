// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWInference
import AWInferenceProtocol
import CryptoKit
import Foundation

enum VoiceConsent: Equatable, Sendable {
    case authorized(owner: String, license: String, proof: Data)
    case recorded(statement: String, recognized: String, recording: Data)
    case designed(prompt: String, model: String)

    var evidence: Data {
        switch self {
        case .authorized(_, _, let proof): proof
        case .recorded(_, _, let recording): recording
        case .designed: Data()
        }
    }
}

struct VoiceReference: Sendable {
    /// 单声道 24 kHz，Float32 小端序。
    let pcm: Data
    let transcript: String
}

struct VoiceRecord: Identifiable, Equatable, Sendable {
    let id: String
    let name: String
    let language: String
    let source: String
    let transcript: String
    let fingerprint: String
    let revision: Int
    let createdAt: Date
    let consent: VoiceConsent
    let revokedAt: Date?
    let missing: [String]
    var isUsable: Bool { revokedAt == nil && missing.isEmpty }

    /// 只有检查归档后才有值。确认仅适用于当时看到的那份文件。
    let archiveDigest: String?
}

enum VoiceVaultError: LocalizedError {
    case invalid, consent, revoked, missing, conflict, archive, review, storage, ledger, unconfirmed, erase, notDownloaded, offline, nested

    var errorDescription: String? {
        switch self {
        case .invalid: "请检查声音信息、原件、文字稿和参考音频的格式与大小。"
        case .consent: "授权证明、本人录音与声明或设计来源不完整，或声明与识别结果不符。"
        case .revoked: "此声音的使用许可已撤销。"
        case .missing: "声音或素材缺失、损坏，请重连原声音包。"
        case .notDownloaded: "这个内置声音还没下载，请在声音库的“内置”里下载后重试。"
        case .offline: "声音库所在的磁盘没有连接，请接上磁盘后重试。"
        case .nested: "新位置在原来的声音库里面，请选别的文件夹。"
        case .conflict: "声音版本有冲突，请核对声音、修订和授权记录。"
        case .archive: "声音包不完整、已损坏或格式不受支持。"
        case .review: "声音包已变化，请重新核对同意记录。"
        case .storage: "声音库索引不可用，请检查本机声音库。"
        case .ledger: "撤销记录已损坏，为免误用已撤销的声音，克隆和导入暂停。请在声音工作室的声音库中处理。"
        case .unconfirmed: "撤销记录是从备份恢复的，此声音可能在备份之后撤销过授权。请在声音工作室的声音库中确认后再用。"
        case .erase: "有文件无法删除，请检查磁盘权限后重试。已撤销的声音仍然停用。"
        }
    }
}

extension VoiceVault {
    static func makeStatement() -> String {
        VoiceChallenge.statement + VoiceChallenge.generate()
    }
}

/// 索引只保存声明和摘要，证明、录音和原件各自按内容存储。
enum VoiceDeclaration: Codable, Equatable, Sendable {
    case authorized(owner: String, license: String)
    case recorded(statement: String, recognized: String)
    case designed(prompt: String, model: String)

    init(_ consent: VoiceConsent) {
        switch consent {
        case let .authorized(owner, license, _):
            self = .authorized(owner: owner, license: license)
        case let .recorded(statement, recognized, _):
            self = .recorded(statement: statement, recognized: recognized)
        case let .designed(prompt, model):
            self = .designed(prompt: prompt, model: model)
        }
    }

    func consent(with evidence: Data) -> VoiceConsent {
        switch self {
        case let .authorized(owner, license): .authorized(owner: owner, license: license, proof: evidence)
        case let .recorded(statement, recognized):
            .recorded(statement: statement, recognized: recognized, recording: evidence)
        case let .designed(prompt, model): .designed(prompt: prompt, model: model)
        }
    }
}

struct VoiceManifest: Codable, Equatable, Sendable {
    let uuid: UUID
    let revision: Int
    let fingerprint: String
    let name: String
    let language: String
    let source: String
    let createdAt: Int64
    let pcmHash: String
    let originalHash: String
    let evidenceHash: String?
    let transcript: String
    let declaration: VoiceDeclaration

    var id: String { "clone:\(uuid.uuidString.lowercased()):\(revision):\(fingerprint)" }

    func record(evidence: Data, revokedAt: Date? = nil, missing: [String] = [],
                archiveDigest: String? = nil) -> VoiceRecord {
        VoiceRecord(id: id, name: name, language: language, source: source, transcript: transcript,
                    fingerprint: fingerprint, revision: revision,
                    createdAt: Date(timeIntervalSince1970: Double(createdAt) / 1000),
                    consent: declaration.consent(with: evidence), revokedAt: revokedAt,
                    missing: missing, archiveDigest: archiveDigest)
    }

    static func hash(_ data: Data) -> String { hex(SHA256.hash(data: data)) }

    static func hex(_ digest: SHA256.Digest) -> String { digest.map { String(format: "%02x", $0) }.joined() }

    static func isDigest(_ text: String) -> Bool {
        text.utf8.count == 64 && text.utf8.allSatisfy { (48...57).contains($0) || (97...102).contains($0) }
    }

    /// 这个版本用到的素材文件（文件名就是摘要）。
    var digests: [String] { [pcmHash, originalHash, evidenceHash].compactMap { $0 } }

    /// 固定长度的音频摘要后接逐字节文字稿，避免不同切分产生同一输入。
    static func fingerprint(pcmHash: String, transcript: String) -> String {
        hash(Data((pcmHash + transcript).utf8))
    }

    static let pcmLimit = SynthesisRequest.maxReferenceBytes
    static let originalLimit = 128 * 1024 * 1024
    static let evidenceLimit = 16 * 1024 * 1024

    func validate() throws {
        guard digests.allSatisfy(Self.isDigest), (1...Int(Int32.max)).contains(revision), createdAt > 0,
              valid(name, 512), valid(language, 64), valid(source), valid(transcript, 32_768),
              transcript.count <= SynthesisRequest.maxTextLength,
              fingerprint == Self.fingerprint(pcmHash: pcmHash, transcript: transcript)
        else { throw VoiceVaultError.invalid }
        try declaration.validate(hasEvidence: evidenceHash != nil)
    }
}

private func valid(_ text: String, _ limit: Int = 4096) -> Bool {
    text.utf8.count <= limit && !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        && !text.unicodeScalars.contains {
            ($0.properties.generalCategory == .control && $0 != "\n") || $0.properties.isBidiControl
        }
}

extension VoiceDeclaration {
    func validate(hasEvidence: Bool) throws {
        let accepted: Bool
        switch self {
        case let .authorized(owner, license):
            accepted = valid(owner) && valid(license) && hasEvidence
        case let .recorded(statement, recognized):
            accepted = valid(statement) && valid(recognized) && hasEvidence
                && statement == VoiceChallenge.statement + statement.suffix(6)
                && VoiceChallenge.matches(recognized, code: String(statement.suffix(6)))
        case let .designed(prompt, model):
            accepted = valid(prompt, 32_768) && prompt.count <= SynthesisRequest.maxTextLength && valid(model) && !hasEvidence
        }
        guard accepted else { throw VoiceVaultError.consent }
    }
}

struct VoiceAssets {
    let pcm: Data
    let original: Data
    let evidence: Data

    func validate() throws {
        guard !original.isEmpty, original.count <= VoiceManifest.originalLimit,
              evidence.count <= VoiceManifest.evidenceLimit,
              pcm.count >= 1_920 * 4, pcm.count <= VoiceManifest.pcmLimit, pcm.count.isMultiple(of: 4),
              pcm.withUnsafeBytes({ bytes in
                  stride(from: 0, to: bytes.count, by: 4).allSatisfy {
                      bytes.loadUnaligned(fromByteOffset: $0, as: Float.self).isFinite
                  }
              })
        else { throw VoiceVaultError.invalid }
    }
}
