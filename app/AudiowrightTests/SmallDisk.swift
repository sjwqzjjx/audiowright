// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
@testable import Audiowright

/// /tmp 下的小磁盘映像，不挂到桌面，不出现在 /Volumes。
final class SmallDisk {
    let url: URL
    private let folder: URL
    private var image: String { folder.appendingPathComponent("disk.dmg").path }
    private var filler: URL { url.appendingPathComponent("filler") }

    init(megabytes: Int) throws {
        folder = URL(fileURLWithPath: "/private/tmp/aw-full-\(UUID().uuidString)")
        url = folder.appendingPathComponent("disk")
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        do {
            try Self.hdiutil(["create", "-size", "\(megabytes)m", "-fs", "HFS+", "-volname", "AWFull", "-quiet", image])
            try attach()
        } catch {
            try? FileManager.default.removeItem(at: folder)
            throw error
        }
    }

    /// 写到系统报满为止，再按需要让出一点。
    func fill(leaving spare: Int64 = 0) throws {
        FileManager.default.createFile(atPath: filler.path, contents: nil)
        let handle = try FileHandle(forWritingTo: filler)
        defer { try? handle.close() }
        for size in [1 << 20, 1 << 12] {
            let block = Data(count: size)
            while (try? handle.write(contentsOf: block)) != nil {}
        }
        if spare > 0 {
            let length = try handle.seekToEnd()
            try handle.truncate(atOffset: length - UInt64(spare))
        }
        try handle.synchronize()
    }

    func free() throws { try FileManager.default.removeItem(at: filler) }

    private func attach() throws {
        try Self.hdiutil(["attach", image, "-nobrowse", "-quiet", "-mountpoint", url.path])
    }

    /// 像直接拔掉外置盘一样强制卸载，正在打开的文件全部失效。
    func unplug() throws { try Self.hdiutil(["detach", url.path, "-force", "-quiet"]) }

    /// 拔掉之后接回原来的位置。
    func replug() throws {
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
        try attach()
    }

    @MainActor func eject() async throws {
        // 不强制卸载：等后台查询收尾，不影响后面的测试。
        for _ in 0..<100 {
            if (try? Self.hdiutil(["detach", url.path, "-quiet"])) != nil { break }
            try await Task.sleep(for: .milliseconds(200))
        }
        // 确认已卸载才删除，绝不递归删进挂载点。
        guard try URL(fileURLWithPath: url.path).resourceValues(forKeys: [.isVolumeKey]).isVolume != true else {
            throw ReleaseDownload.Failure("测试磁盘没有卸载：\(url.path)")
        }
        try FileManager.default.removeItem(at: folder)
    }

    private static func hdiutil(_ arguments: [String]) throws {
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/bin/hdiutil")
        process.arguments = arguments
        try process.run()
        process.waitUntilExit()
        guard process.terminationStatus == 0 else {
            throw ReleaseDownload.Failure("hdiutil \(arguments[0]) 失败（\(process.terminationStatus)）")
        }
    }
}
