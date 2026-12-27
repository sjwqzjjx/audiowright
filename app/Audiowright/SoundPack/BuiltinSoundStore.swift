// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import Observation

/// 内置素材的下载。下到所有书籍共用的素材库，用到书里时再复制进项目。
@Observable
@MainActor
final class BuiltinSoundStore {
    enum Phase: Equatable { case waiting, loading, failed(String) }
    typealias Fetch = @Sendable (URL) async throws -> Data

    static let shared = BuiltinSoundStore()
    private static let workers = 4
    private static let mirrorKey = "builtinSoundMirror"
    private static let reserve: Int64 = 200 << 20

    let library: BuiltinSounds
    /// 已装好的：指纹 → 素材编号。用户自己导入过同样的内容时，编号是用户那条的。
    private(set) var installed: [String: String] = [:]
    private(set) var phases: [String: Phase] = [:]
    private(set) var total = 0
    private(set) var done = 0
    var message: String?
    /// 镜像地址；空表示用默认地址。
    var mirror: String { didSet { defaults.set(mirror, forKey: Self.mirrorKey) } }

    private(set) var root: URL
    /// 正在搬移素材库，这期间不能往里写。
    private var moving = false
    @ObservationIgnored private let sounds: SoundLibrary
    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored private let fetch: Fetch
    @ObservationIgnored private let available: (@Sendable () -> Int64?)?
    /// 正在取的素材。几处同时要同一个时只下一次。
    @ObservationIgnored private var running: [String: Task<SoundAsset, any Error>] = [:]
    private var queue: [BuiltinSound] = []
    /// 这一批里正在下载的个数。
    private var active = 0
    @ObservationIgnored private var failures = 0

    init(library: BuiltinSounds = .shared, root: URL = SoundLibrary.sharedRoot, sounds: SoundLibrary = .shared,
         defaults: UserDefaults = .standard, fetch: @escaping Fetch = BuiltinSoundStore.download,
         available: (@Sendable () -> Int64?)? = nil) {
        self.library = library
        self.root = root
        self.sounds = sounds
        self.defaults = defaults
        self.fetch = fetch
        self.available = available
        mirror = defaults.string(forKey: Self.mirrorKey) ?? ""
    }

    var isRunning: Bool { active > 0 || !queue.isEmpty }
    var failed: [BuiltinSound] {
        library.sounds.filter { if case .failed = phases[$0.id] { true } else { false } }
    }

    func isInstalled(_ sound: BuiltinSound) -> Bool { installed[sound.fingerprint] != nil }
    /// 只能删下载来的，用户自己导入的要到“我的素材”里删。
    func canRemove(_ sound: BuiltinSound) -> Bool { installed[sound.fingerprint] == sound.assetID }
    func pending(_ list: [BuiltinSound]) -> [BuiltinSound] { list.filter { !isInstalled($0) } }

    func refresh() async {
        do {
            let assets = try await sounds.present(root: root).filter { library[SoundReference($0)] != nil }
            installed = Dictionary(assets.map { ($0.fingerprint, $0.id) }, uniquingKeysWith: { first, _ in first })
        } catch {
            installed = [:]
            message = "读不出已下载的素材：\(error.localizedDescription)"
        }
    }

    /// 搬移素材库。`body` 返回之后要用的位置；抛错时位置不变。
    func relocate(_ body: () async throws -> URL) async throws {
        guard !isRunning, running.isEmpty else { throw SoundMoveFailure.busy }
        guard !moving else { throw SoundMoveFailure.moving }
        moving = true
        defer { moving = false }
        root = try await body()
        phases = [:]
        message = nil
        await refresh()
    }

    // MARK: 单个

    /// 马上要用的一个：装好了直接返回，否则下载并安装。
    func obtain(_ sound: BuiltinSound) async throws -> SoundAsset {
        guard !moving else { throw SoundMoveFailure.moving }
        if let task = running[sound.id] { return try await task.value }
        let task = Task { try await self.load(sound) }
        running[sound.id] = task
        phases[sound.id] = .loading
        defer { running[sound.id] = nil }
        do {
            let asset = try await task.value
            installed[sound.fingerprint] = asset.id
            phases[sound.id] = nil
            return asset
        } catch {
            phases[sound.id] = .failed(error.localizedDescription)
            throw error
        }
    }

    /// 复制一份到项目里，混音只用项目自己的素材。
    func obtain(_ sound: BuiltinSound, for project: URL) async throws -> SoundAsset {
        if let own = await sounds.installed(sound, root: project) { return own }
        _ = try await obtain(sound)
        return try await sounds.adopt(sound, from: root, to: project)
    }

    private func load(_ sound: BuiltinSound) async throws -> SoundAsset {
        if let asset = await sounds.installed(sound, root: root) { return asset }
        guard !ReleaseStorage.isDisconnected(root) else { throw SoundError.offline }
        let url = try address(of: sound)
        try requireSpace(for: [sound])
        return try await sounds.install(sound, file: fetch(url), root: root)
    }

    /// 删掉公共素材库里下载的文件，之后可以重新下载。
    func remove(_ sound: BuiltinSound) async throws {
        if let asset = try await sounds.present(root: root).first(where: { $0.id == sound.assetID }) {
            try await sounds.remove(asset, projectURL: root)
        }
        await refresh()
    }

    // MARK: 批量

    func download(_ list: [BuiltinSound]) {
        let waiting = Set(queue.map(\.id))
        let wanted = pending(list).filter { !waiting.contains($0.id) && phases[$0.id] != .loading }
        guard !wanted.isEmpty else { return }
        message = nil
        do {
            guard !moving else { throw SoundMoveFailure.moving }
            try requireSpace(for: queue + wanted)
        } catch {
            message = error.localizedDescription
            return
        }
        for sound in wanted { phases[sound.id] = .waiting }
        queue += wanted
        total += wanted.count
        pump()
    }

    /// 清空队列。正在下载的几个会下完，不白下。
    func cancel() {
        guard isRunning else { return }
        for sound in queue { phases[sound.id] = nil }
        total -= queue.count
        queue = []
        message = "已停止下载。已经装好的素材可以照常使用。"
    }

    /// 测试用：等当前这批结束。
    func waitUntilIdle() async { while isRunning { try? await Task.sleep(for: .milliseconds(5)) } }

    /// 补足同时下载的个数。停止后马上再下载，也能回到满额。
    private func pump() {
        while active < Self.workers, !queue.isEmpty {
            let sound = queue.removeFirst()
            active += 1
            Task {
                // 失败原因已记在 phases 里，显示在那一行。
                do { _ = try await obtain(sound) } catch { failures += 1 }
                active -= 1
                done += 1
                if isRunning { pump() } else { finish() }
            }
        }
    }

    private func finish() {
        if failures > 0, message == nil { message = "有 \(failures) 个素材没有下载成功，可以重试。" }
        (total, done, failures) = (0, 0, 0)
    }

    // MARK: 下载

    private func address(of sound: BuiltinSound) throws -> URL {
        let text = mirror.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let base = text.isEmpty ? library.releases[sound.kind] : text,
              let url = try? ReleaseDownload.site(base) else { throw BuiltinSoundFailure.address }
        return url.appendingPathComponent("\(sound.id).flac")
    }

    private func requireSpace(for list: [BuiltinSound]) throws {
        let need = list.reduce(Self.reserve) { $0 + $1.installedBytes }
        guard let free = available.map({ $0() }) ?? ReleaseStorage.volume(at: root).available, free < need else { return }
        throw BuiltinSoundFailure.space(ByteCountFormatter.string(fromByteCount: need - free, countStyle: .file))
    }

    /// 单个文件不到 20 MB，整份下载；网络抖动自动重试。
    nonisolated static let download: Fetch = { url in
        var attempt = 0
        while true {
            do {
                let result = try await ReleaseDownload.request(URLRequest(url: url))
                guard result.status == 200 else { throw BuiltinSoundFailure.damaged }
                return result.data
            } catch where ReleaseDownload.transient(error) && attempt < 3 {
                attempt += 1
                try await Task.sleep(for: .seconds(1 << attempt))
            } catch where ReleaseDownload.transient(error) {
                throw BuiltinSoundFailure.offline
            } catch is ReleaseDownload.Rejected {
                throw BuiltinSoundFailure.missing
            }
        }
    }
}
