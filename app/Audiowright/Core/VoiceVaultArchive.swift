// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import zlib

/// .awvoice v1：明文 ZIP。摘要用于核对内容与同意范围，不能证明外部签发人的身份。
struct VoiceArchive {
    let manifest: VoiceManifest
    let assets: VoiceAssets

    private struct Consent: Codable {
        let version: Int
        let id: String
        let metadataHash: String
        let declaration: VoiceDeclaration
    }

    private static func json(_ value: some Encodable) throws -> Data {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        return try encoder.encode(value)
    }

    private static func consent(_ manifest: VoiceManifest, metadata: Data) throws -> Data {
        try json(Consent(version: 1, id: manifest.id, metadataHash: VoiceManifest.hash(metadata),
                         declaration: manifest.declaration))
    }

    func encode() throws -> Data {
        let metadata = try Self.json(manifest)
        return try VoiceZIP.encode([metadata, Self.consent(manifest, metadata: metadata),
                                    Data(manifest.transcript.utf8), assets.pcm, assets.original, assets.evidence])
    }

    static func decode(_ data: Data) throws -> Self {
        let files = try VoiceZIP.decode(data)
        let metadata = files[0]
        let manifest = try JSONDecoder().decode(VoiceManifest.self, from: metadata)
        try manifest.validate()
        // 要求规范编码，拒绝重复字段、未识别的撤销标志和前后不一致的声明。
        guard try json(manifest) == metadata, try consent(manifest, metadata: metadata) == files[1],
              Data(manifest.transcript.utf8) == files[2] else { throw VoiceVaultError.archive }
        let assets = VoiceAssets(pcm: files[3], original: files[4], evidence: Data(files[5]))
        try assets.validate()
        guard VoiceManifest.hash(assets.pcm) == manifest.pcmHash,
              VoiceManifest.hash(assets.original) == manifest.originalHash,
              (assets.evidence.isEmpty ? nil : VoiceManifest.hash(assets.evidence)) == manifest.evidenceHash
        else { throw VoiceVaultError.archive }
        return Self(manifest: manifest, assets: assets)
    }
}

/// 固定顺序的 ZIP STORE 子集。不按包内路径落盘，不接受压缩、链接、额外文件或多个目录。
enum VoiceZIP {
    private static let layout = [
        ("metadata.json", 512 * 1024), ("consent.json", 256 * 1024), ("transcript.txt", 32_768),
        ("reference.f32le", VoiceManifest.pcmLimit), ("original.bin", VoiceManifest.originalLimit),
        ("evidence.bin", VoiceManifest.evidenceLimit)
    ]
    static let limit = layout.reduce(4096) { $0 + $1.1 }

    /// 同一套字段生成本地头和中央目录，读取时逐字节比对，包括 CRC、长度和偏移。
    private static func header(name: String, data: Data, offset: Int, directory: inout Data) -> Data {
        let crc = data.withUnsafeBytes { bytes in
            crc32(0, bytes.bindMemory(to: UInt8.self).baseAddress, UInt32(bytes.count))
        }
        var fields = Data()
        fields.words(10, 0, 0, 0, 33) // 最低版本 1.0、无标志、存储、1980-01-01
        fields.dwords(Int(crc), data.count, data.count)
        fields.words(name.utf8.count, 0)
        directory.dwords(0x02014b50)
        directory.words(20)
        directory.append(fields)
        directory.words(0, 0, 0)
        directory.dwords(0, offset)
        directory.append(contentsOf: name.utf8)
        var local = Data()
        local.dwords(0x04034b50)
        local.append(fields)
        local.append(contentsOf: name.utf8)
        return local
    }

    private static func finish(_ directory: inout Data, offset: Int) {
        let size = directory.count
        directory.dwords(0x06054b50)
        directory.words(0, 0, layout.count, layout.count)
        directory.dwords(size, offset)
        directory.words(0)
    }

    static func encode(_ files: [Data]) throws -> Data {
        guard files.count == layout.count else { throw VoiceVaultError.archive }
        var result = Data(), directory = Data()
        for ((name, limit), data) in zip(layout, files) {
            guard data.count <= limit else { throw VoiceVaultError.archive }
            result.append(header(name: name, data: data, offset: result.count, directory: &directory))
            result.append(data)
        }
        finish(&directory, offset: result.count)
        result.append(directory)
        return result
    }

    static func decode(_ data: Data) throws -> [Data] {
        var files = [Data](), directory = Data()
        var offset = data.startIndex
        for (name, limit) in layout {
            let start = offset + 30 + name.utf8.count
            guard start <= data.endIndex else { throw VoiceVaultError.archive }
            let length = data[(offset + 18)..<(offset + 22)].withUnsafeBytes {
                Int(UInt32(littleEndian: $0.loadUnaligned(as: UInt32.self)))
            }
            guard length <= limit, length <= data.endIndex - start else { throw VoiceVaultError.archive }
            let payload = data[start..<(start + length)]
            let expected = header(name: name, data: payload, offset: offset - data.startIndex, directory: &directory)
            guard data[offset..<start] == expected else { throw VoiceVaultError.archive }
            files.append(payload)
            offset = start + length
        }
        finish(&directory, offset: offset - data.startIndex)
        guard data[offset...] == directory else { throw VoiceVaultError.archive }
        return files
    }
}

private extension Data {
    mutating func words(_ values: Int...) {
        for value in values {
            Swift.withUnsafeBytes(of: UInt16(value).littleEndian) { append(contentsOf: $0) }
        }
    }

    mutating func dwords(_ values: Int...) {
        for value in values {
            Swift.withUnsafeBytes(of: UInt32(value).littleEndian) { append(contentsOf: $0) }
        }
    }
}
