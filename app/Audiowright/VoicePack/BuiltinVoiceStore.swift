// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import Observation

/// 内置声音的下载与安装。离开声音库页面后继续下载；中断后已装好的留着，再点一次只补缺的。
@Observable
@MainActor
final class BuiltinVoiceStore {
    enum Phase: Equatable { case waiting, loading, failed(String) }
    enum Source: Sendable { case network, folder(URL) }
    typealias Fetch = @Sendable (URL) async throws -> Data

    private static let workers = 4
    /// 攒够几个再写一次索引，全部下载时少写几百遍。
    private static let batchSize = 8
    private static let mirrorKey = "builtinVoiceMirror"

    let library: BuiltinVoices
    private(set) var installed: Set<String> = []
    private(set) var phases: [String: Phase] = [:]
    private(set) var total = 0
    private(set) var done = 0
    var message: String?
    /// 镜像地址；空表示用默认地址。
    var mirror: String { didSet { defaults.set(mirror, forKey: Self.mirrorKey) } }

    @ObservationIgnored var onFinished: @MainActor () async -> Void = {}
    /// 每个声音有了结果：装好为 true，失败或取消为 false。
    @ObservationIgnored var onSettled: @MainActor (BuiltinVoice, Bool) -> Void = { _, _ in }
    @ObservationIgnored private let vault: VoiceVault
    @ObservationIgnored private let defaults: UserDefaults
    @ObservationIgnored private let fetch: Fetch
    @ObservationIgnored private let available: @Sendable () -> Int64?
    @ObservationIgnored private var queue: [(voice: BuiltinVoice, source: Source)] = []
    @ObservationIgnored private var buffer: [(voice: BuiltinVoice, file: Data)] = []
    @ObservationIgnored private var changed = false
    /// 正在下载的个数。
    @ObservationIgnored private var active = 0
    /// 有人等着听：排到最前，下好立刻安装。
    @ObservationIgnored private var urgent = Set<String>()
    private var task: Task<Void, Never>?

    init(library: BuiltinVoices = .shared, vault: VoiceVault = .shared, defaults: UserDefaults = .standard,
         fetch: @escaping Fetch = BuiltinVoiceStore.download,
         available: @escaping @Sendable () -> Int64? = { ReleaseStorage.volume(at: AppSettings.savedProjectsDirectory()).available }) {
        self.library = library
        self.vault = vault
        self.defaults = defaults
        self.fetch = fetch
        self.available = available
        mirror = defaults.string(forKey: Self.mirrorKey) ?? ""
    }

    var isRunning: Bool { task != nil }
    var starters: [BuiltinVoice] { library.voices.filter(\.starter) }
    var failed: [BuiltinVoice] {
        library.voices.filter { if case .failed = phases[$0.id] { true } else { false } }
    }

    func isInstalled(_ voice: BuiltinVoice) -> Bool { installed.contains(voice.voiceID) }
    func pending(_ voices: [BuiltinVoice]) -> [BuiltinVoice] { voices.filter { !isInstalled($0) } }

    /// 声音库重读后更新。下载途中读到的可能是旧列表，只增不减。
    func sync(_ records: [VoiceRecord]) {
        let found = Set(records.filter { $0.isUsable && library.contains($0.id) }.map(\.id))
        installed = isRunning ? installed.union(found) : found
    }

    // MARK: 下载

    /// 马上要听的一个。返回 false 表示没能开始。
    func downloadFirst(_ voice: BuiltinVoice) -> Bool {
        download([voice])
        if let at = queue.firstIndex(where: { $0.voice.id == voice.id }) { queue.insert(queue.remove(at: at), at: 0) }
        let started = phases[voice.id] == .waiting || phases[voice.id] == .loading
        if started { urgent.insert(voice.id) }
        return started
    }

    func download(_ voices: [BuiltinVoice], from source: Source = .network) {
        let wanted = pending(voices).filter { phases[$0.id] != .waiting && phases[$0.id] != .loading }
        guard !wanted.isEmpty else { return }
        message = nil
        do {
            if case .network = source { _ = try address() }
            try requireSpace(for: wanted)
        } catch {
            message = error.localizedDescription
            return
        }
        for voice in wanted { phases[voice.id] = .waiting }
        queue += wanted.map { ($0, source) }
        total += wanted.count
        if task == nil { start() }
    }

    /// 从已经下好的文件夹安装，不联网。
    func install(from folder: URL) {
        let found = pending(library.voices).filter { Self.file($0, in: folder) != nil }
        guard !found.isEmpty else {
            message = BuiltinVoiceFailure.nothing.errorDescription
            return
        }
        download(found, from: .folder(folder))
    }

    /// 立即清空队列。收尾期间再点下载，会在收尾后接着开始。
    func cancel() {
        guard let task, !task.isCancelled else { return }
        task.cancel()
        queue = []
        urgent = []
        message = "已停止下载。已经装好的声音可以照常使用。"
        for (id, phase) in phases where phase == .waiting || phase == .loading {
            phases[id] = nil
            if let voice = library.voices.first(where: { $0.id == id }) { onSettled(voice, false) }
        }
    }

    /// 测试用：等当前这批结束。
    func waitUntilIdle() async { while let task { await task.value } }

    private func start() {
        task = Task {
            await withTaskGroup(of: Void.self) { group in
                for _ in 0..<Self.workers { group.addTask { await self.work() } }
            }
            await flush()
            if changed {
                changed = false
                // 停止下载后也要刷新声音列表，所以不能沿用已取消的任务。
                await Task { await onFinished() }.value
            }
            finish()
        }
    }

    private func finish() {
        let count = failed.count
        if count > 0, !Task.isCancelled { message = "有 \(count) 个声音没有下载成功，可以重试。" }
        (total, done) = (queue.count, 0)
        task = nil
        if !queue.isEmpty { start() }
    }

    private func work() async {
        while !Task.isCancelled {
            guard !queue.isEmpty else {
                // 别的还在下载时留着，途中追加的才能并行下。
                guard active > 0 else { return }
                try? await Task.sleep(for: .milliseconds(100))
                continue
            }
            let (voice, source) = queue.removeFirst()
            active += 1
            await process(voice, source)
            active -= 1
        }
    }

    private func process(_ voice: BuiltinVoice, _ source: Source) async {
        guard !isInstalled(voice) else {
            phases[voice.id] = nil
            done += 1
            return
        }
        phases[voice.id] = .loading
        do {
            buffer.append((voice, try await read(voice, source)))
            if buffer.count >= Self.batchSize || queue.isEmpty || urgent.contains(voice.id) { await flush() }
        } catch {
            done += 1
            // 取消时状态已经清过，可能又重新排上了，不去动它。
            if !Task.isCancelled { settle(voice, error) }
        }
    }

    private func settle(_ voice: BuiltinVoice, _ error: (any Error)?) {
        urgent.remove(voice.id)
        phases[voice.id] = error.map { .failed($0.localizedDescription) }
        onSettled(voice, error == nil)
    }

    private func read(_ voice: BuiltinVoice, _ source: Source) async throws -> Data {
        switch source {
        case .network:
            return try await fetch(address().appendingPathComponent("\(voice.id).wav"))
        case .folder(let folder):
            return try await Task.detached {
                guard let url = Self.file(voice, in: folder) else { throw BuiltinVoiceFailure.missing }
                return try VoiceVaultStorage.read(url, limit: VoiceManifest.originalLimit)
            }.value
        }
    }

    /// 取消时也把已经下好的装上，不白下。
    private func flush() async {
        let items = buffer
        buffer = []
        guard !items.isEmpty else { return }
        let vault = vault
        let results = await Task.detached { vault.install(items) }.value
        for (item, error) in zip(items, results) {
            if error == nil {
                installed.insert(item.voice.voiceID)
                changed = true
            }
            settle(item.voice, error)
            done += 1
        }
    }

    private func address() throws -> URL {
        let text = mirror.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let url = try? ReleaseDownload.site(text.isEmpty ? library.release : text)
        else { throw BuiltinVoiceFailure.address }
        return url
    }

    private func requireSpace(for voices: [BuiltinVoice]) throws {
        let waiting = queue.map(\.voice) + voices
        let need = waiting.reduce(0) { $0 + $1.installedBytes } + 200 << 20
        guard let free = available(), free < need else { return }
        throw BuiltinVoiceFailure.space(ByteCountFormatter.string(fromByteCount: need - free, countStyle: .file))
    }

    // MARK: 删除

    /// 删掉本机文件，之后可以重新下载，编号不变。
    func remove(_ voices: [BuiltinVoice]) async throws {
        let ids = Set(voices.map(\.voiceID)), vault = vault
        try await Task.detached { try vault.uninstall(ids) }.value
        installed.subtract(ids)
    }

    // MARK: 文件来源

    nonisolated static func file(_ voice: BuiltinVoice, in folder: URL) -> URL? {
        ["\(voice.id).wav", "wav/\(voice.id).wav"].map(folder.appendingPathComponent)
            .first { FileManager.default.fileExists(atPath: $0.path) }
    }

    /// 单个文件不到 2 MB，整份下载；网络抖动自动重试。
    nonisolated static let download: Fetch = { url in
        var attempt = 0
        while true {
            do {
                let result = try await ReleaseDownload.request(URLRequest(url: url))
                guard result.status == 200 else { throw BuiltinVoiceFailure.damaged }
                return result.data
            } catch where ReleaseDownload.transient(error) && attempt < 3 {
                attempt += 1
                try await Task.sleep(for: .seconds(1 << attempt))
            } catch where ReleaseDownload.transient(error) {
                throw BuiltinVoiceFailure.offline
            } catch is ReleaseDownload.Rejected {
                throw BuiltinVoiceFailure.missing
            }
        }
    }
}
