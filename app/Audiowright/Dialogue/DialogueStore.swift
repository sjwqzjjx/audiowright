// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AVFoundation
import CryptoKit
import Foundation

enum DialogueAudio {
    static func hash(_ data: Data) -> String {
        SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
    }

    static func read(_ url: URL, limit: Int) throws -> Data {
        guard url.isFileURL else { throw DialogueError("只接受本地文件。") }
        let fd = open(url.path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK)
        guard fd >= 0 else { throw DialogueError("无法读取对白文件。") }
        let handle = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        defer { try? handle.close() }
        var info = stat()
        guard fstat(fd, &info) == 0, info.st_mode & S_IFMT == S_IFREG, info.st_nlink == 1,
              info.st_size > 0, info.st_size <= limit, let data = try handle.read(upToCount: limit+1),
              data.count == info.st_size else { throw DialogueError("文件缺失、过大或是链接。") }
        return data
    }

    /// 在私有目录解码已核对过的字节，防止路径在校验和解码间被调换。
    static func decode(_ data: Data) throws -> [Float] {
        let url = FileManager.default.temporaryDirectory.appending(path: UUID().uuidString + ".wav")
        try data.write(to: url, options: .withoutOverwriting)
        defer { try? FileManager.default.removeItem(at: url) }
        var ref: ExtAudioFileRef?
        guard ExtAudioFileOpenURL(url as CFURL, &ref) == noErr, let ref else { throw DialogueError("无法打开 WAV。") }
        defer { ExtAudioFileDispose(ref) }
        var format = AudioStreamBasicDescription()
        var size = UInt32(MemoryLayout.size(ofValue: format))
        guard ExtAudioFileGetProperty(ref, kExtAudioFileProperty_FileDataFormat, &size, &format) == noErr,
              format.mChannelsPerFrame == 1, format.mFormatID == kAudioFormatLinearPCM,
              (8000...96000).contains(format.mSampleRate),
              let output = AVAudioFormat(standardFormatWithSampleRate: 48_000, channels: 1),
              ExtAudioFileSetProperty(ref, kExtAudioFileProperty_ClientDataFormat, size,
                                      output.streamDescription) == noErr else {
            throw DialogueError("请选择三分钟内的单声道 PCM WAV。")
        }
        var buffer = [Float](repeating: 0, count: 8192)
        var result = [Float]()
        while true {
            try Task.checkCancellation()
            var count: UInt32 = 8192
            let status = buffer.withUnsafeMutableBytes { bytes in
                var list = AudioBufferList(mNumberBuffers: 1, mBuffers: AudioBuffer(
                    mNumberChannels: 1, mDataByteSize: count * 4, mData: bytes.baseAddress))
                return ExtAudioFileRead(ref, &count, &list)
            }
            guard status == noErr, result.count + Int(count) <= DialogueMaster.maximum else {
                throw DialogueError("无法转换或音频超过三分钟。")
            }
            if count == 0 { break }
            result += buffer.prefix(Int(count))
        }
        try DialogueMaster.validate([result], count: 1)
        return result
    }

    static func write(_ pcm: [Float], to url: URL) throws {
        try DialogueMaster.validate([pcm], count: 1)
        let count = AVAudioFrameCount(pcm.count)
        guard let format = AVAudioFormat(standardFormatWithSampleRate: 48_000, channels: 1),
              let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: count),
              let destination = buffer.floatChannelData?[0] else { throw DialogueError("无法写入音频。") }
        buffer.frameLength = count
        pcm.withUnsafeBufferPointer { destination.update(from: $0.baseAddress!, count: pcm.count) }
        let file = try AVAudioFile(forWriting: url, settings: format.settings)
        try file.write(from: buffer)
    }
}

/// 每对首尾句锚点有独立历史，与场景行 id 无关，场景重新标记后仍能找到。母带和补句按内容寻址，最后才原子提交历史游标。
struct DialogueStore: Sendable {
    private struct Revision: Codable {
        let source: [DialogueLine]
        let original: String
        let marks: [[DialogueMark]]
        let joins: [Int: Int]
        let cuts: [Int]
        let lines: [DialogueLine]
        let patches: [Int: String]
        let flags: [Int: String]
        let heard: [String]
        let limits: DialogueLimits
        // 下面几项是后加的，旧历史里没有。
        var leads: [Int]?
        var kinds: [Int: DialoguePatchKind]?
        var tails: [Int: Int]?
    }

    private struct History: Codable {
        var revisions: [String] = []
        var index = -1
    }

    private static let lock = NSLock()
    let folder: URL
    private let index: URL
    private let first: String
    private let last: String

    init(project: URL, scene: Int64, lines: [DialogueLine]) {
        self.init(project: project, scene: scene, first: lines.first?.uid ?? "", last: lines.last?.uid ?? "")
    }

    init(project: URL, scene: Int64, first: String, last: String) {
        folder = project.appending(path: "dialogue", directoryHint: .isDirectory)
        self.first = first
        self.last = last
        index = folder.appending(path: "range-\(DialogueAudio.hash(Data("\(first)|\(last)".utf8))).json")
    }

    /// 旧版把场景行 id 编进文件名。场景重新标记后 id 会变，所以按锚点找，取最近用过的一份。
    private func legacy() throws -> URL? {
        let files = try FileManager.default.contentsOfDirectory(
            at: folder, includingPropertiesForKeys: [.contentModificationDateKey])
        let matches = files.filter { file in
            guard file.pathExtension == "json", let scene = Int64(file.lastPathComponent.prefix { $0 != "-" }) else { return false }
            let key = DialogueAudio.hash(Data("\(scene)|\(first)|\(last)".utf8))
            return file.lastPathComponent == "\(scene)-\(key).json"
        }
        return try matches.map { ($0, try $0.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate ?? .distantPast) }
            .max { $0.1 < $1.1 }?.0
    }

    private func history() throws -> History {
        let fm = FileManager.default
        guard fm.fileExists(atPath: folder.path) else { return History() }
        guard try fm.attributesOfItem(atPath: folder.path)[.type] as? FileAttributeType == .typeDirectory else {
            throw DialogueError("对白目录不能使用链接。")
        }
        guard let source = try fm.fileExists(atPath: index.path) ? index : legacy() else { return History() }
        let h = try JSONDecoder().decode(History.self, from: DialogueAudio.read(source, limit: 1<<20))
        guard h.revisions.indices.contains(h.index) else { throw DialogueError("对白历史已损坏。") }
        return h
    }

    private func put(_ data: Data, suffix: String) throws -> String {
        let hash = DialogueAudio.hash(data)
        let url = folder.appending(path: hash + suffix)
        if FileManager.default.fileExists(atPath: url.path) {
            guard try DialogueAudio.read(url, limit: data.count) == data else { throw DialogueError("对白素材损坏。") }
        } else {
            try data.write(to: url, options: .withoutOverwriting)
        }
        return hash
    }

    private func fetch(_ key: String, suffix: String, limit: Int) throws -> Data {
        guard key.utf8.count == 64, key.allSatisfy(\.isHexDigit) else { throw DialogueError("素材标识无效。") }
        let data = try DialogueAudio.read(folder.appending(path: key + suffix), limit: limit)
        guard DialogueAudio.hash(data) == key else { throw DialogueError("对白文件校验失败。") }
        return data
    }

    func save(_ master: DialogueMaster) throws {
        try Self.lock.withLock {
            var h = try history()
            if !FileManager.default.fileExists(atPath: folder.path) {
                try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false,
                                                       attributes: [.posixPermissions: 0o700])
            }
            func audio(_ pcm: [Float]) throws -> String {
                try pcm.withUnsafeBytes { try put(Data($0), suffix: ".f32") }
            }
            let revision = try Revision(source: master.source, original: audio(master.original),
                marks: master.marks, joins: master.joins, cuts: master.cuts,
                lines: master.lines, patches: master.patches.mapValues(audio), flags: master.flags,
                heard: master.transcripts, limits: master.limits, leads: master.leads, kinds: master.kinds, tails: master.tails)
            let encoder = JSONEncoder()
            encoder.outputFormatting = .sortedKeys
            let bytes = try encoder.encode(revision)
            guard bytes.count <= 8<<20 else { throw DialogueError("对白对齐表过大。") }
            let id = try put(bytes, suffix: ".revision")
            if h.index >= 0, h.revisions[h.index] == id { return }
            h.revisions = Array(h.revisions.prefix(h.index + 1).suffix(99)) + [id]
            h.index = h.revisions.count - 1
            try encoder.encode(h).write(to: index, options: .atomic)
        }
    }

    private func decode(_ id: String) throws -> DialogueMaster {
        let r = try JSONDecoder().decode(Revision.self, from: fetch(id, suffix: ".revision", limit: 8<<20))
        var remaining = DialogueMaster.maximum * 2
        func audio(_ key: String) throws -> [Float] {
            let data = try fetch(key, suffix: ".f32", limit: min(remaining, DialogueMaster.maximum) * 4)
            guard data.count % 4 == 0 else { throw DialogueError("音频帧不完整。") }
            remaining -= data.count / 4
            var samples = [Float](repeating: 0, count: data.count / 4)
            _ = samples.withUnsafeMutableBytes { data.copyBytes(to: $0) }
            try DialogueMaster.validate([samples], count: 1)
            return samples
        }
        var result = try DialogueMaster(lines: r.source, pcm: audio(r.original), marks: r.marks, joins: r.joins)
        guard result.cuts == r.cuts else { throw DialogueError("切点与母带不匹配。") }
        try result.restore(lines: r.lines, patches: r.patches.mapValues(audio), flags: r.flags,
                           heard: r.heard, limits: r.limits, leads: r.leads, kinds: r.kinds, tails: r.tails)
        return result
    }

    func load() throws -> DialogueMaster? {
        try Self.lock.withLock {
            let h = try history()
            return h.index < 0 ? nil : try decode(h.revisions[h.index])
        }
    }

    func move(_ delta: Int, verify: (DialogueMaster) throws -> Void = { _ in }) throws -> DialogueMaster {
        try Self.lock.withLock {
            var h = try history()
            guard (delta == 1 || delta == -1), h.revisions.indices.contains(h.index + delta) else {
                throw DialogueError("没有更多对白修订。")
            }
            h.index += delta
            let result = try decode(h.revisions[h.index])
            try verify(result)
            try JSONEncoder().encode(h).write(to: index, options: .atomic)
            return result
        }
    }
}
