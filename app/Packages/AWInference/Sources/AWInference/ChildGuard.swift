// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Darwin
import Foundation
import os
import AWInferenceProtocol

private let log = Logger(subsystem: "org.audiowright.inference", category: "ChildGuard")

/// 进程身份：pid 会被系统复用，必须连同启动时刻和程序路径一起核对，才能确认是自己起的那个。
struct ProcessIdentity: Codable, Equatable {
    let pid: Int32
    let startSeconds: UInt64
    let startMicroseconds: UInt64
    let path: String

    /// 进程不存在或读不到信息时返回 nil。
    init?(pid: Int32) {
        var info = proc_bsdinfo()
        let size = Int32(MemoryLayout<proc_bsdinfo>.size)
        guard proc_pidinfo(pid, PROC_PIDTBSDINFO, 0, &info, size) == size else { return nil }
        var buffer = [CChar](repeating: 0, count: Int(MAXPATHLEN) * 4)
        guard proc_pidpath(pid, &buffer, UInt32(buffer.count)) > 0 else { return nil }
        self.pid = pid
        startSeconds = info.pbi_start_tvsec
        startMicroseconds = info.pbi_start_tvusec
        path = String(cString: buffer)
    }

    var isAlive: Bool { Self(pid: pid) == self }
}

/// 看护生成工具的小进程。它从推理服务的管道读数据：服务正常收尾时写一行告知，
/// 服务退出或崩溃时管道关闭，它就结束仍在运行的工具。工具自己不看父进程，也不必改它们。
final class ChildGuard {
    /// 先记下启动时刻，动手前再核对一次，不误伤复用同一 pid 的进程。
    private static let script = """
    read -r pid || exit 0
    start=$("$1" -o lstart= -p "$pid")
    read -r finished && exit 0
    [ -n "$start" ] && [ "$("$1" -o lstart= -p "$pid")" = "$start" ] && kill -9 "$pid"
    exit 0
    """

    private let process = Process()
    let pipe = Pipe()

    /// ps 只在测试里换掉，用来模拟 pid 被复用。
    init(ps: String = "/bin/ps") throws {
        // 看护进程先退出时，写管道应得到错误而不是被信号结束整个服务。
        signal(SIGPIPE, SIG_IGN)
        process.executableURL = URL(fileURLWithPath: "/bin/sh")
        process.arguments = ["-c", Self.script, "aw-child-guard", ps]
        process.environment = [:]
        process.standardInput = pipe
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        try process.run()
        try? pipe.fileHandleForReading.close()
    }

    func protect(_ pid: Int32) throws { try write("\(pid)\n") }

    /// 工具已经退出：让看护进程自行结束。
    func finish() {
        do { try write("done\n") } catch { log.info("看护进程已提前结束") }
        try? pipe.fileHandleForWriting.close()
    }

    private func write(_ text: String) throws {
        try pipe.fileHandleForWriting.write(contentsOf: Data(text.utf8))
    }
}

/// 生成用的临时目录。里面记着是谁建的、起了哪个工具，服务异常退出后下次启动时据此清理。
struct GenerationWorkspace {
    static let prefix = "aw-generation-"
    private static let ownerFile = "owner.json"

    struct Owner: Codable {
        let service: ProcessIdentity
        var tool: ProcessIdentity?
    }

    let url: URL
    private let service: ProcessIdentity

    init(in parent: URL = FileManager.default.temporaryDirectory) throws {
        guard let service = ProcessIdentity(pid: getpid()) else {
            throw InferenceError(.serviceUnavailable, "无法准备本机生成。")
        }
        self.service = service
        url = parent.appendingPathComponent(Self.prefix + UUID().uuidString)
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: false,
                                                attributes: [.posixPermissions: 0o700])
        try record(tool: nil)
    }

    func record(tool pid: Int32?) throws {
        let owner = Owner(service: service, tool: pid.flatMap(ProcessIdentity.init))
        try JSONEncoder().encode(owner).write(to: url.appendingPathComponent(Self.ownerFile), options: .atomic)
    }

    func remove() { try? FileManager.default.removeItem(at: url) }

    /// 清理上一个服务异常退出留下的工具进程和目录。服务还活着的不动；身份对不上的进程不动。
    /// 没有归属记录的目录（旧版本留下的）放满一天才删。
    static func cleanStale(in parent: URL = FileManager.default.temporaryDirectory) {
        let fm = FileManager.default
        let names = (try? fm.contentsOfDirectory(atPath: parent.path)) ?? []
        for name in names where name.hasPrefix(prefix) {
            let folder = parent.appendingPathComponent(name)
            let data = try? Data(contentsOf: folder.appendingPathComponent(ownerFile))
            if let owner = data.flatMap({ try? JSONDecoder().decode(Owner.self, from: $0) }) {
                guard !owner.service.isAlive else { continue }
                if let tool = owner.tool, tool.isAlive {
                    log.notice("结束上次服务遗留的生成进程 pid=\(tool.pid)")
                    kill(tool.pid, SIGKILL)
                }
            } else {
                let modified = (try? fm.attributesOfItem(atPath: folder.path))?[.modificationDate] as? Date
                guard let modified, modified < Date(timeIntervalSinceNow: -86_400) else { continue }
            }
            try? fm.removeItem(at: folder)
        }
    }
}
