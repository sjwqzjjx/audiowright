// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import AWInference
import AWInferenceProtocol
import Observation

/// 渲染器用的档位：按推理设置（内存上限、最多同时合成）算出的首选模型和通道数。
/// 缓存按目标快照查找，写回时另记实际服务档位与快照。
struct RenderProfile: Equatable, Sendable {
    let modelID: ModelID
    let lanes: Int
    /// 模型目录。快照要从这里读；直接指定档位（测试）时为 nil。
    var root: String?
    var snapshots: [ModelID: String] = [:]
    var base: ModelID { modelID == .qwen3CustomVoice0_6B ? .base06B : .base17B }
    var presetKey: String { key(modelID) }
    var cloneKey: String { key(base) }
    func key(_ id: ModelID) -> String { id.rawValue + (snapshots[id].map { "@" + $0 } ?? "") }

    /// 能不能据此判断旧成品该不该重做。目录读不到或模型没找到时不知道会用什么模型，不能动成品。
    func canJudge(_ id: ModelID) -> Bool { root == nil || snapshots[id] != nil }

    /// 只用内存里已经读到的快照，不碰磁盘，可以在视图里调用。没读过的目录在后台补读。
    @MainActor static func make(config: ServiceConfig) -> RenderProfile {
        let plan = MemoryBudget.plan(limitMB: config.memoryLimitMB, requested: config.preferSmall == true ? .qwen3CustomVoice0_6B : nil, maxLanes: config.maxLanes)
        var profile = RenderProfile(modelID: plan.modelID, lanes: plan.lanes)
        profile.root = config.modelsRoot
        ModelSnapshots.shared.prefetch(config.modelsRoot)
        return profile.filled()
    }

    /// 重新读一次模型目录（后台、限时）。目录没响应时用上次读到的，返回的 stalled 为 true。
    @MainActor func resolved() async -> (profile: RenderProfile, stalled: Bool) {
        guard let root else { return (self, false) }
        let done = await ModelSnapshots.shared.resolve(root)
        return (filled(), !done)
    }

    @MainActor private func filled() -> RenderProfile {
        guard let root else { return self }
        let known = ModelSnapshots.shared.known(root) ?? [:]
        var result = self
        result.snapshots = known.filter { $0.key == modelID || $0.key == base }
        return result
    }

    /// “Qwen3-TTS 1.7B”
    var modelName: String {
        switch modelID {
        case .qwen3CustomVoice0_6B: "Qwen3-TTS 0.6B"
        case .qwen3CustomVoice1_7B: "Qwen3-TTS 1.7B"
        case .base06B: "Qwen3-TTS Base 0.6B"
        case .base17B: "Qwen3-TTS Base 1.7B"
        case .voiceDesign17B: "Qwen3-TTS VoiceDesign 1.7B"
        }
    }

    /// “Qwen3-TTS 1.7B × 2 条通道”
    var summary: String { "\(modelName) × \(lanes) 条通道" }
}

/// 各模型目录里已安装的快照。读盘只在后台线程进行：外置盘可能睡眠或挂起，读操作几十秒不返回，
/// 主线程只看内存里的结果。同一目录同时只有一次读取，卡住时不会堆积线程。
@Observable
@MainActor
final class ModelSnapshots {
    typealias Found = [ModelID: String]
    static let shared = ModelSnapshots()

    private var entries: [String: Found] = [:]
    @ObservationIgnored private var reading: [String: Task<Found, Never>] = [:]
    /// 已经等过一次限时还没返回的目录：在它返回之前不再等。
    @ObservationIgnored private var stuck: Set<String> = []
    @ObservationIgnored var timeout: Duration = .seconds(3)
    /// 真正读盘的函数（测试可换成卡住或固定的结果）。
    @ObservationIgnored var read: @Sendable (String) -> Found = ModelSnapshots.scan

    nonisolated static func scan(_ root: String) -> Found {
        let catalog = ModelCatalog(root: URL(fileURLWithPath: root))
        return Found(uniqueKeysWithValues: ModelID.allCases.compactMap { id in
            catalog.find(id).map { (id, $0.directory.lastPathComponent) }
        })
    }

    /// 上次读到的结果；nil 表示还没读到（不等于没安装）。
    func known(_ root: String) -> Found? { entries[root] }

    func prefetch(_ root: String) {
        if entries[root] == nil, reading[root] == nil { _ = start(root) }
    }

    /// 重新读取，最多等 timeout。返回 false 表示目录没有响应，读取仍在后台继续。
    @discardableResult
    func resolve(_ root: String) async -> Bool {
        if stuck.contains(root) { return false }
        let task = start(root)
        let limit = timeout
        let done = await withCheckedContinuation { (result: CheckedContinuation<Bool, Never>) in
            let once = FirstReply(result)
            Task { _ = await task.value; once.send(true) }
            Task { try? await Task.sleep(for: limit); once.send(false) }
        }
        if !done { stuck.insert(root) }
        return done
    }

    /// 等卡住的读取返回。没有卡住的读取时立即返回。
    func settled(_ root: String) async { _ = await reading[root]?.value }

    private func start(_ root: String) -> Task<Found, Never> {
        if let task = reading[root] { return task }
        let read = read
        let task = Task { @MainActor in
            let found = await withCheckedContinuation { result in
                DispatchQueue.global(qos: .userInitiated).async { result.resume(returning: read(root)) }
            }
            reading[root] = nil
            stuck.remove(root)
            if entries[root] != found { entries[root] = found }
            return found
        }
        reading[root] = task
        return task
    }

    /// 读取完成和限时到点，先到的算数。
    @MainActor private final class FirstReply {
        private var result: CheckedContinuation<Bool, Never>?
        init(_ result: CheckedContinuation<Bool, Never>) { self.result = result }
        func send(_ value: Bool) {
            result?.resume(returning: value)
            result = nil
        }
    }
}
