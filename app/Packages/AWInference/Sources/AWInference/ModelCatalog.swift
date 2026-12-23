// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import AWInferenceProtocol

public struct ModelInfo: Sendable, Equatable {
    public var id: ModelID
    public var directory: URL
    public var config: ModelConfig

    public init(id: ModelID, directory: URL, config: ModelConfig) {
        self.id = id
        self.directory = directory
        self.config = config
    }
}

public struct ResolvedModel: Sendable, Equatable {
    public var info: ModelInfo
    public var lanes: Int
    public var degradedReason: String?

    public init(info: ModelInfo, lanes: Int, degradedReason: String? = nil) {
        self.info = info
        self.lanes = lanes
        self.degradedReason = degradedReason
    }
}

/// 按 HF 缓存结构（models--org--name/snapshots/<hash>）查找模型。
public struct ModelCatalog: Sendable {
    public let root: URL

    public init(root: URL) {
        self.root = root
    }

    /// 取最新的、含 config.json 的快照；blobs 里还有 *.incomplete 视为没下完。
    public func find(_ id: ModelID) -> ModelInfo? {
        guard let dir = snapshotDirectory(id) else { return nil }
        guard let config = try? ModelConfig.read(directory: dir, modelID: id) else { return nil }
        return ModelInfo(id: id, directory: dir, config: config)
    }

    public func resolve(limitMB: Int, requested: ModelID?, maxLanes: Int = MemoryBudget.defaultMaxLanes) throws(InferenceError) -> ResolvedModel {
        try table().resolve(limitMB: limitMB, requested: requested, maxLanes: maxLanes)
    }

    /// 一次读完所有模型的快照。之后的选档、派发只查内存，不再碰磁盘。
    public func table() -> ModelTable {
        var entries: [ModelID: Result<ModelInfo, InferenceError>] = [:]
        for id in ModelID.allCases where snapshotDirectory(id) != nil {
            do throws(InferenceError) {
                entries[id] = .success(try load(id))
            } catch {
                entries[id] = .failure(error)
            }
        }
        return ModelTable(root: root, entries: entries)
    }

    private func load(_ id: ModelID) throws(InferenceError) -> ModelInfo {
        guard let dir = snapshotDirectory(id) else {
            throw InferenceError(.modelNotFound, "找不到模型 \(id.rawValue)（目录：\(root.path)）")
        }
        do {
            return ModelInfo(id: id, directory: dir, config: try ModelConfig.read(directory: dir, modelID: id))
        } catch let error as InferenceError {
            throw error
        } catch {
            throw InferenceError(.modelLoadFailed, "读取 config.json 失败：\(dir.path)：\(error.localizedDescription)")
        }
    }

    private func snapshotDirectory(_ id: ModelID) -> URL? {
        snapshots(for: id.huggingFaceRepo).first {
            FileManager.default.fileExists(atPath: $0.appendingPathComponent("config.json").path)
        }
    }

    /// 合成和回听共用离线缓存。优先使用显式目录，同时支持启动脚本传入的 hub 上一级目录。
    func snapshots(for repository: String) -> [URL] {
        let fm = FileManager.default
        let name = "models--" + repository.replacingOccurrences(of: "/", with: "--")
        return [root, root.appendingPathComponent("hub")].flatMap { base -> [URL] in
            let repo = base.appendingPathComponent(name)
            let blobs = (try? fm.contentsOfDirectory(atPath: repo.appendingPathComponent("blobs").path)) ?? []
            guard !blobs.contains(where: { $0.hasSuffix(".incomplete") }) else { return [] }
            let directory = repo.appendingPathComponent("snapshots")
            let urls = (try? fm.contentsOfDirectory(at: directory, includingPropertiesForKeys: [.contentModificationDateKey],
                                                    options: .skipsHiddenFiles)) ?? []
            func modified(_ url: URL) -> Date {
                (try? url.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate) ?? .distantPast
            }
            return urls.sorted { modified($0) > modified($1) }
        }
    }
}

/// 某一时刻模型目录的内容。目录里有快照但读不出配置的记为失败，没有快照的不在表里。
public struct ModelTable: Sendable {
    public let root: URL
    let entries: [ModelID: Result<ModelInfo, InferenceError>]

    public init(root: URL, entries: [ModelID: Result<ModelInfo, InferenceError>]) {
        self.root = root
        self.entries = entries
    }

    public func find(_ id: ModelID) -> ModelInfo? { try? entries[id]?.get() }

    public func resolve(limitMB: Int, requested: ModelID?, maxLanes: Int = MemoryBudget.defaultMaxLanes) throws(InferenceError) -> ResolvedModel {
        let plan = MemoryBudget.plan(limitMB: limitMB, requested: requested, maxLanes: maxLanes)
        if let entry = entries[plan.modelID] {
            return ResolvedModel(info: try entry.get(), lanes: plan.lanes)
        }
        let fallback = ModelID.qwen3CustomVoice0_6B
        guard requested == nil, plan.modelID == .qwen3CustomVoice1_7B, let entry = entries[fallback] else {
            throw InferenceError(.modelNotFound, "找不到模型 \(plan.modelID.rawValue)（目录：\(root.path)）")
        }
        return ResolvedModel(info: try entry.get(),
                             lanes: MemoryBudget.lanes(limitMB: limitMB, for: fallback, maxLanes: maxLanes),
                             degradedReason: "缺少 1.7B 模型，已改用 0.6B")
    }
}
