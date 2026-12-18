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
        guard let config = try? ModelConfig.read(directory: dir) else { return nil }
        return ModelInfo(id: id, directory: dir, config: config)
    }

    public func resolve(limitMB: Int, requested: ModelID?, maxLanes: Int = MemoryBudget.defaultMaxLanes) throws(InferenceError) -> ResolvedModel {
        let plan = MemoryBudget.plan(limitMB: limitMB, requested: requested, maxLanes: maxLanes)
        if snapshotDirectory(plan.modelID) != nil {
            return ResolvedModel(info: try load(plan.modelID), lanes: plan.lanes)
        }
        let fallback = ModelID.qwen3CustomVoice0_6B
        guard requested == nil, plan.modelID == .qwen3CustomVoice1_7B,
              snapshotDirectory(fallback) != nil
        else {
            throw InferenceError(.modelNotFound, "找不到模型 \(plan.modelID.rawValue)（目录：\(root.path)）")
        }
        return ResolvedModel(info: try load(fallback),
                             lanes: MemoryBudget.lanes(limitMB: limitMB, for: fallback, maxLanes: maxLanes),
                             degradedReason: "缺少 1.7B 模型，已改用 0.6B")
    }

    private func load(_ id: ModelID) throws(InferenceError) -> ModelInfo {
        guard let dir = snapshotDirectory(id) else {
            throw InferenceError(.modelNotFound, "找不到模型 \(id.rawValue)（目录：\(root.path)）")
        }
        do {
            return ModelInfo(id: id, directory: dir, config: try ModelConfig.read(directory: dir))
        } catch let error as InferenceError {
            throw error
        } catch {
            throw InferenceError(.modelLoadFailed, "读取 config.json 失败：\(dir.path)：\(error.localizedDescription)")
        }
    }

    private func snapshotDirectory(_ id: ModelID) -> URL? {
        let fm = FileManager.default
        let repo = root.appendingPathComponent("models--" + id.huggingFaceRepo.replacingOccurrences(of: "/", with: "--"))
        let blobs = (try? fm.contentsOfDirectory(atPath: repo.appendingPathComponent("blobs").path)) ?? []
        if blobs.contains(where: { $0.hasSuffix(".incomplete") }) { return nil }
        let snapshotsDir = repo.appendingPathComponent("snapshots")
        guard let names = try? fm.contentsOfDirectory(atPath: snapshotsDir.path) else { return nil }
        let dated: [(URL, Date)] = names.compactMap { name in
            let url = snapshotsDir.appendingPathComponent(name)
            let date = (try? url.resourceValues(forKeys: [.contentModificationDateKey]))?.contentModificationDate
            return (url, date ?? .distantPast)
        }
        return dated.sorted { $0.1 > $1.1 }
            .map(\.0)
            .first { fm.fileExists(atPath: $0.appendingPathComponent("config.json").path) }
    }
}
