// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Darwin
import Foundation

/// 录音和处理中间文件的统一存放处。每次启动用一个新目录，异常退出后由下次启动清掉。
struct VoiceTemporary: Sendable {
    static let shared = VoiceTemporary(
        root: FileManager.default.temporaryDirectory.appendingPathComponent("Audiowright-Recordings", isDirectory: true))

    let root: URL
    /// 目录名为“进程号-随机编号”：进程号会被系统复用，随机编号用来认出本次启动的目录。
    private let session: String

    init(root: URL) {
        self.root = root
        session = "\(getpid())-\(UUID().uuidString)"
    }

    func file(_ ext: String) throws -> URL {
        try directory().appendingPathComponent(UUID().uuidString).appendingPathExtension(ext)
    }

    func makeWorkspace() throws -> URL {
        let url = try directory().appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: false,
                                                attributes: [.posixPermissions: 0o700])
        return url
    }

    private func directory() throws -> URL {
        let url = root.appendingPathComponent(session, isDirectory: true)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true,
                                                attributes: [.posixPermissions: 0o700])
        return url
    }

    /// 只删本 App 已退出的进程留下的目录，另一个仍在运行的实例不受影响。
    func cleanStale() {
        let names = (try? FileManager.default.contentsOfDirectory(atPath: root.path)) ?? []
        for name in names where name != session {
            guard let pid = name.split(separator: "-").first.flatMap({ Int32($0) }), pid > 0,
                  pid == getpid() || !Self.isSameApp(pid) else { continue }
            try? FileManager.default.removeItem(at: root.appendingPathComponent(name))
        }
    }

    /// 进程号可能已被别的程序复用，要看可执行文件是不是同名。
    private static func isSameApp(_ pid: Int32) -> Bool {
        guard let theirs = executable(pid), let mine = executable(getpid()) else { return false }
        return theirs == mine
    }

    private static func executable(_ pid: Int32) -> String? {
        var buffer = [UInt8](repeating: 0, count: Int(MAXPATHLEN) * 4)
        let length = proc_pidpath(pid, &buffer, UInt32(buffer.count))
        guard length > 0 else { return nil }
        return (String(decoding: buffer.prefix(Int(length)), as: UTF8.self) as NSString).lastPathComponent
    }
}
