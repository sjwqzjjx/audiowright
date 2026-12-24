// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

/// 内置声音库里的一个声音。目录随 App 自带，音频要下载。
/// 编号由目录固定，同一个声音在每台电脑上都一样，换电脑打开项目时能认出来并补下。
struct BuiltinVoice: Codable, Identifiable, Hashable, Sendable {
    let id: String
    let name: String
    let language: String
    let dialect: String
    let gender: String
    let age: String
    let uses: [String]
    let trait: String
    let seconds: Double
    let bytes: Int64
    let sha256: String
    /// 音频转成 Float32 参考音后的摘要。
    let pcmHash: String
    let transcript: String
    /// 听起来相近的声音（目录 id）。
    let similar: [String]
    let model: String
    let starter: Bool
    /// 存进项目的声音 id。
    let voiceID: String

    static let mandarin = "普通话"

    /// 在本机占用的空间：原件（16 位）加参考音（32 位）。
    var installedBytes: Int64 { bytes * 3 }
    var person: String { age + (gender == "男" ? "男声" : "女声") }
    var detail: String { "\(dialect) · \(person) · \(uses.joined(separator: "、"))" }
    /// 下拉列表里归到哪一组。
    var group: String { "内置 · " + (dialect == Self.mandarin ? person : dialect) }
    var narrates: Bool { !Set(uses).isDisjoint(with: ["旁白", "说书"]) }

    /// 自动选角能不能用：语言要与书一致，方言只能由用户手动指定。
    func castable(in book: String) -> Bool {
        language == book && (language != "zh" || dialect == Self.mandarin)
    }

    var coreGender: Gender { gender == "男" ? .male : .female }
    var coreAge: AgeGroup {
        switch age {
        case "儿童": .child
        case "少年", "青年": .young
        case "老年": .elder
        default: .adult
        }
    }

    func manifest() throws -> VoiceManifest {
        let parts = voiceID.split(separator: ":")
        guard parts.count == 4, let uuid = UUID(uuidString: String(parts[1])), let revision = Int(parts[2])
        else { throw VoiceVaultError.invalid }
        let result = VoiceManifest(
            uuid: uuid, revision: revision,
            fingerprint: VoiceManifest.fingerprint(pcmHash: pcmHash, transcript: transcript),
            name: name, language: language, source: "内置声音库（AI 生成）", createdAt: BuiltinVoices.publishedAt,
            pcmHash: pcmHash, originalHash: sha256, evidenceHash: nil, transcript: transcript,
            declaration: .designed(prompt: trait, model: model))
        try result.validate()
        guard result.id == voiceID else { throw VoiceVaultError.invalid }
        return result
    }

    /// 核对下载的文件并转成参考音。
    func decode(_ file: Data) throws -> Data {
        guard file.count == bytes, VoiceManifest.hash(file) == sha256,
              let pcm = WAV.mono24k(file), VoiceManifest.hash(pcm) == pcmHash else { throw BuiltinVoiceFailure.damaged }
        return pcm
    }
}

enum BuiltinVoiceFailure: LocalizedError {
    case damaged, missing, offline, address, space(String), nothing

    var errorDescription: String? {
        switch self {
        case .damaged: "文件校验失败，没有安装"
        case .missing: "下载地址里没有这个文件"
        case .offline: "网络连接失败"
        case .address: "请使用不带账号密码的 HTTPS 下载地址。"
        case .space(let text): "磁盘空间不足，还差 \(text)，没有开始下载。"
        case .nothing: "这个文件夹里没有可以安装的内置声音（文件名形如 zh01.wav），或者都已经装好了。"
        }
    }
}

/// 随 App 自带的目录。
struct BuiltinVoices: Sendable {
    static let shared = load()
    /// 每台电脑上的声音记录要完全一致，所以用固定的发布时间。
    static let publishedAt: Int64 = 1_798_070_400_000

    let voices: [BuiltinVoice]
    /// 下载地址，后接“目录 id.wav”。
    let release: String
    private let byVoiceID: [String: Int]
    private let voiceIDs: [String: String]
    /// 内置声音不涉及他人授权，撤销记录损坏后的停用和逐个确认都不针对它们。
    let keys: Set<String>

    init(voices: [BuiltinVoice], release: String) {
        self.voices = voices
        self.release = release
        byVoiceID = Dictionary(voices.enumerated().map { ($1.voiceID, $0) }, uniquingKeysWith: { first, _ in first })
        voiceIDs = Dictionary(voices.map { ($0.id, $0.voiceID) }, uniquingKeysWith: { first, _ in first })
        keys = Set(voices.flatMap { v in
            [v.voiceID.split(separator: ":")[1].uppercased(), v.pcmHash, v.sha256]
        })
    }

    subscript(voiceID: String) -> BuiltinVoice? { byVoiceID[voiceID].map { voices[$0] } }
    func index(_ voiceID: String) -> Int? { byVoiceID[voiceID] }
    func voiceID(of id: String) -> String? { voiceIDs[id] }
    func contains(_ voiceID: String) -> Bool { byVoiceID[voiceID] != nil }

    private struct File: Decodable {
        let version: Int
        let release: String
        let voices: [BuiltinVoice]
    }

    private static func load() -> BuiltinVoices {
        guard let url = Bundle.main.url(forResource: "builtin-voices", withExtension: "json"),
              let data = try? Data(contentsOf: url), let file = try? JSONDecoder().decode(File.self, from: data),
              file.version == 1 else {
            assertionFailure("内置声音目录读不出")
            return BuiltinVoices(voices: [], release: "")
        }
        return BuiltinVoices(voices: file.voices, release: file.release)
    }
}

extension WAV {
    /// 只读 24 kHz 单声道 16 位 PCM，转成小端 Float32；其他格式返回 nil。
    static func mono24k(_ file: Data) -> Data? {
        let bytes = [UInt8](file)
        func number(_ at: Int, _ count: Int) -> Int { (0..<count).reduce(0) { $0 | Int(bytes[at + $1]) << (8 * $1) } }
        func tag(_ at: Int) -> String { String(decoding: bytes[at..<at + 4], as: UTF8.self) }
        guard bytes.count > 44, tag(0) == "RIFF", tag(8) == "WAVE" else { return nil }
        var at = 12, valid = false
        while at + 8 <= bytes.count {
            let size = number(at + 4, 4), body = at + 8
            guard body + size <= bytes.count else { return nil }
            if tag(at) == "fmt " {
                guard size >= 16, number(body, 2) == 1, number(body + 2, 2) == 1, number(body + 4, 4) == 24_000,
                      number(body + 14, 2) == 16 else { return nil }
                valid = true
            } else if tag(at) == "data" {
                guard valid, size > 0, size.isMultiple(of: 2) else { return nil }
                let samples = stride(from: body, to: body + size, by: 2).map {
                    Float(Int16(bitPattern: UInt16(bytes[$0]) | UInt16(bytes[$0 + 1]) << 8)) / 32_768
                }
                return samples.withUnsafeBytes { Data($0) }
            }
            at = body + size + size % 2
        }
        return nil
    }
}
