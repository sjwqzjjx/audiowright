// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWInference
import AWInferenceProtocol
import Foundation
import Observation

/// 辅助工具可以独立安装，不进入朗读模型列表。
struct ReleaseModelChoice: Hashable, Sendable {
    let rawValue: String
    let huggingFaceRepo: String
    let tts: ModelID?

    static let all = ModelID.allCases.map {
        Self(rawValue: $0.rawValue, huggingFaceRepo: $0.huggingFaceRepo, tts: $0)
    } + [
        Self(rawValue: "qwen3-asr-0.6b-4bit", huggingFaceRepo: "mlx-community/Qwen3-ASR-0.6B-4bit", tts: nil),
        Self(rawValue: "silero-vad", huggingFaceRepo: "mlx-community/silero-vad", tts: nil),
        Self(rawValue: "deepfilternet-mlx", huggingFaceRepo: "mlx-community/DeepFilterNet-mlx", tts: nil)
    ]

    /// 推理端现在能不能用它。与合成、回听、降噪选模型的是同一段代码，界面不会说一套做一套。
    func usable(in root: URL) -> Bool {
        let catalog = ModelCatalog(root: root)
        if let tts { return catalog.find(tts) != nil }
        switch rawValue {
        case "silero-vad": return catalog.speechDetector != nil
        case "deepfilternet-mlx": return catalog.speechFilter != nil
        default: return catalog.speechRecognizer != nil
        }
    }

    /// 下载完成、发布快照之前核对配置。
    func check(_ directory: URL, plan: ReleaseDownload) throws {
        if let tts {
            _ = try ModelConfig.read(directory: directory, modelID: tts)
            return
        }
        let data = try Data(contentsOf: directory.appendingPathComponent(plan.configPath))
        guard try JSONSerialization.jsonObject(with: data) is [String: Any] else {
            throw ReleaseDownload.Failure("辅助模型配置无效。")
        }
    }
}

/// 模型下载的状态。由 App 持有，切换设置页或关闭设置不会中断；退出 App 后可从已保存的部分继续。
@Observable
@MainActor
final class ReleaseDownloadStore {
    static let shared = ReleaseDownloadStore()

    /// 开始前给用户确认的内容。
    struct Request: Equatable {
        let root: URL
        /// 目录是这次新选的，确认后写进设置。
        let isNewRoot: Bool
        let text: String
        let warnsStartupDisk: Bool
    }

    typealias Install = @Sendable (ReleaseDownload, URL, String, ReleaseModelChoice,
                                   @escaping @Sendable (Double) -> Void,
                                   @escaping @Sendable (Int) -> Void) async throws -> ReleaseDownload.Outcome

    var selected = ReleaseModelChoice.all[0]
    var mirror = "https://huggingface.co"
    private(set) var plan: ReleaseDownload?
    private(set) var request: Request?
    private(set) var fraction: Double = 0
    private(set) var message = ""
    private(set) var residues: [ReleaseStorage.Residue] = []
    /// 所选目录里的当前模型推理端能否使用（任一修订）。读盘在后台，外置盘睡眠时不卡界面。
    private(set) var installed = false
    /// 每次成功加一。
    private(set) var completed = 0
    /// 成功后通知 App 重读模型目录；设置页关闭后仍然有效。
    @ObservationIgnored var onInstalled: @MainActor () async -> Void = {}
    private var task: Task<Void, Never>?
    /// 页面当前的模型目录。下载途中可能改过，残留和状态都以它为准。
    @ObservationIgnored private var currentRoot: URL?
    /// 每次重读加一，丢弃过期的结果。
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private let volume: @Sendable (URL) -> ReleaseStorage.Volume
    @ObservationIgnored private let install: Install

    var isRunning: Bool { task != nil }

    init(volume: @escaping @Sendable (URL) -> ReleaseStorage.Volume = { ReleaseStorage.volume(at: $0) },
         install: @escaping Install = ReleaseDownloadStore.liveInstall) {
        self.volume = volume
        self.install = install
    }

    nonisolated static let liveInstall: Install = { plan, root, mirror, choice, progress, retrying in
        try await plan.install(root: root, mirror: mirror, progress: { done, total in
            progress(Double(done) / Double(max(1, total)))
        }, retrying: retrying, check: { try choice.check($0, plan: plan) })
    }

    // MARK: - 清单

    func loadBundled() {
        guard !isRunning else { return }
        plan = nil
        request = nil
        message = ""
        if let url = Bundle.main.url(forResource: selected.rawValue, withExtension: "json") { load(url) }
    }

    func load(_ url: URL) {
        plan = nil
        request = nil
        message = ""
        do {
            guard let bytes = try url.resourceValues(forKeys: [.fileSizeKey]).fileSize, bytes <= 2_000_000
            else { throw ReleaseDownload.Failure("清单过大。") }
            let result = try JSONDecoder().decode(ReleaseDownload.self, from: Data(contentsOf: url))
            try result.validate(repository: selected.huggingFaceRepo)
            plan = result
        } catch { message = error.localizedDescription }
    }

    // MARK: - 下载

    /// 点“下载或继续”。没选过模型目录时先选，绝不默认写进启动磁盘；空间不足在这里拦下。
    func prepare(root: URL, hasChosenRoot: Bool, choose: () -> URL?) async {
        guard !isRunning, let plan else { return }
        message = ""
        request = nil
        guard let target = hasChosenRoot ? root : choose() else {
            message = "还没有选择模型目录，没有下载。"
            return
        }
        let probe = volume
        let check = await Task.detached { () -> Result<(ReleaseDownload?, ReleaseStorage.Volume, Int64?), any Error> in
            Result {
                try ReleaseDownload.requireMounted(target)
                let disk = probe(target)
                return (plan.remaining(root: target), disk, plan.missingSpace(root: target, available: disk.available))
            }
        }.value
        // 等磁盘期间用户可能换了模型或已经开始别的下载。
        guard !isRunning, self.plan?.revision == plan.revision else { return }
        let job: ReleaseDownload?, disk: ReleaseStorage.Volume, missing: Int64?
        switch check {
        case .success(let value): (job, disk, missing) = value
        case .failure(let error):
            message = CoreErrorText.releaseMessage(error)
            return
        }
        if job == nil && hasChosenRoot {
            // 同一版本已在，直接校验，不需要确认空间。
            begin(plan, root: target)
            return
        }
        if let missing, let job {
            message = "“\(disk.name)”空间不足：需要下载 \(Self.size(job.total))，还差 \(Self.size(missing))。请腾出空间，或更改模型目录。"
            return
        }
        let free = disk.available.map { "剩余 \(Self.size($0))" } ?? "剩余空间未知"
        let place = disk.isStartup ? "启动磁盘“\(disk.name)”" : "“\(disk.name)”"
        let text: String
        if let job, job.files.count < plan.files.count {
            text = "\(place)的这个目录里已有该模型，但缺 \(job.files.count) 个文件。将只补下 \(Self.size(job.total))（\(free)），"
                + "已有文件不改动：\(target.path)"
        } else if let job {
            text = "将下载 \(Self.size(job.total)) 到\(place)（\(free)）：\(target.path)"
        } else {
            text = "\(place)的这个目录里已有该模型，确认后校验并使用：\(target.path)"
        }
        request = Request(root: target, isNewRoot: !hasChosenRoot, text: text, warnsStartupDisk: disk.isStartup && job != nil)
    }

    func cancelRequest() { request = nil }

    /// 确认后开始；返回需要写进设置的新目录。
    func confirm() -> URL? {
        guard let request, let plan, !isRunning else { return nil }
        self.request = nil
        begin(plan, root: request.root)
        return request.isNewRoot ? request.root : nil
    }

    func pause() { task?.cancel() }

    private func begin(_ plan: ReleaseDownload, root: URL) {
        let choice = selected, site = mirror, install = install
        fraction = 0
        message = "完成后会校验全部文件，再启用新快照。"
        task = Task {
            do {
                let outcome = try await install(plan, root, site, choice, { value in
                    Task { @MainActor [weak self] in self?.advance(value) }
                }, { attempt in
                    Task { @MainActor [weak self] in self?.message = "网络中断，正在自动重试（第 \(attempt) 次）…" }
                })
                message = (outcome == .alreadyInstalled ? "目录里已有这个版本，校验通过，没有重复下载。" : "文件校验完成。")
                    + (await Self.obstacle(choice, plan: plan, root: root) ?? "")
                completed += 1
                await onInstalled()
            } catch is CancellationError {
                message = "已暂停，已保存的部分可继续下载。"
            } catch {
                message = Task.isCancelled ? "已暂停，可继续下载。" : CoreErrorText.releaseMessage(error)
            }
            task = nil
            refresh(root: currentRoot ?? root)
        }
    }

    /// 文件都对，但推理端仍认不出时的原因和出路。
    private static func obstacle(_ choice: ReleaseModelChoice, plan: ReleaseDownload, root: URL) async -> String? {
        await Task.detached {
            guard !choice.usable(in: root),
                  ReleaseStorage.residues(root: root, repository: plan.repository).contains(where: \.blocksModel) else { return nil }
            return "但缓存里还有其他工具没下完的文件，这个模型暂时用不了。请在下方清理未完成的下载，已校验的文件不受影响。"
        }.value
    }

    private func advance(_ value: Double) {
        guard isRunning else { return }
        // 重试成功后换回平常的提示。
        if value > fraction, message.hasPrefix("网络中断") { message = "完成后会校验全部文件，再启用新快照。" }
        fraction = max(fraction, value)
    }

    // MARK: - 残留

    var residueBytes: Int64 { residues.reduce(0) { $0 + $1.bytes } }

    /// 缓存里有其他工具没下完的文件，推理端因此不认当前模型。
    var isBlocked: Bool { residues.contains(where: \.blocksModel) }

    /// 后台重读 root 里的已安装状态和残留。
    func refresh(root: URL) {
        if currentRoot != root {
            residues = []
            installed = false
        }
        currentRoot = root
        Task { await reload() }
    }

    private func reload() async {
        guard let root = currentRoot else { return }
        generation += 1
        let turn = generation, choice = selected
        let (found, usable) = await Task.detached {
            (ReleaseStorage.residues(root: root, repository: choice.huggingFaceRepo), choice.usable(in: root))
        }.value
        guard turn == generation else { return }
        residues = found
        installed = usable
    }

    /// 只清理 root 里列给用户看过的残留。
    func cleanResidues(root: URL) async {
        guard !isRunning, root == currentRoot else { return }
        let items = residues
        do {
            let freed = try await Task.detached { try ReleaseStorage.clean(items) }.value
            message = "已清理未完成的下载，释放 \(Self.size(freed))。"
        } catch {
            message = "清理失败：\(CoreErrorText.releaseMessage(error))"
        }
        await reload()
        let left = residues.filter(items.contains).count
        if left > 0 { message += "有 \(left) 项可能正在下载，没有清理，请稍后再试。" }
        // 清掉后推理端可能就认得了，让 App 重读模型目录。
        if items.contains(where: \.blocksModel) { await onInstalled() }
    }

    /// 测试用：等当前下载结束。
    func waitUntilIdle() async { await task?.value }

    static func size(_ bytes: Int64) -> String {
        ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file)
    }
}

private extension CoreErrorText {
    /// 下载自己的错误已是中文说明，其余走统一映射。
    static func releaseMessage(_ error: any Error) -> String {
        (error as? ReleaseDownload.Failure)?.errorDescription ?? message(error)
    }
}
