// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation
import Observation

/// 导出拆分方式（界面用）。
enum ExportSplitChoice: String, CaseIterable, Hashable {
    case perVolume, wholeBook, perChapter

    var title: String {
        switch self {
        case .perVolume: "每卷一个文件"
        case .wholeBook: "整本一个"
        case .perChapter: "每章一个"
        }
    }

    var ffi: ExportSplit {
        switch self {
        case .perVolume: .perVolume
        case .wholeBook: .wholeBook
        case .perChapter: .perChapter
        }
    }
}

enum ExportVersionChoice: String, CaseIterable, Hashable {
    case mix, voice, both

    var title: String {
        switch self {
        case .mix: "混音"
        case .voice: "纯人声"
        case .both: "两版都导出"
        }
    }
}

/// 响度预设的界面文案。
extension LoudnessPreset {
    var title: String {
        switch self {
        case .standard: "标准"
        case .acx: "ACX"
        case .podcast: "播客"
        }
    }

    var note: String {
        switch self {
        case .standard: "人声每章 -18 LUFS（有没有配乐都一样），峰值不超过 -3 dBFS。适合自己听或大多数有声书平台。"
        case .acx: "ACX 要求：RMS -23～-18 dB（目标 -20），峰值不超过 -3 dBFS，底噪不超过 -60 dB。底噪只检测、不降噪，超标时在结果里提示。只影响导出，试听仍按标准响度播放。"
        case .podcast: "播客常用：-16 LUFS，真峰值不超过 -1 dBTP。只影响导出，试听仍按标准响度播放。"
        }
    }
}

/// 输出采样率的界面文案。
extension ExportSampleRate {
    var hz: UInt32 {
        switch self {
        case .hz24000: 24_000
        case .hz44100: 44_100
        case .hz48000: 48_000
        }
    }

    var title: String {
        switch self {
        case .hz24000: "24 kHz"
        case .hz44100: "44.1 kHz"
        case .hz48000: "48 kHz"
        }
    }
}

/// 输出声道的界面文案。
extension ExportChannels {
    var count: UInt32 { self == .mono ? 1 : 2 }
    var title: String { self == .mono ? "单声道" : "立体声" }
}

/// 封面来源的界面文案。
extension ExportCoverChoice {
    var title: String {
        switch self {
        case .imported: "导入时的封面"
        case .custom: "自选图片"
        case .noCover: "不嵌入封面"
        }
    }
}

/// 导出面板的状态：选项（拆分、范围、比特率、SRT、输出目录）→ 导出中（分阶段进度，可取消）→ 完成 / 失败。
/// 导出走 `Project.exportVersions`，取消任务就停下，已写好的文件保留。
@Observable
@MainActor
final class ExportController {
    /// 界面上可选的码率；实际只显示编码器在所选采样率和声道下支持的那些。
    static let candidateBitrates: [UInt32] = [48, 64, 96, 128, 160, 192, 256]
    static let loudnessPresets: [LoudnessPreset] = [.standard, .acx, .podcast]
    static let sampleRates: [ExportSampleRate] = [.hz24000, .hz44100, .hz48000]
    static let channelChoices: [ExportChannels] = [.mono, .stereo]
    private static var bitrateCache: [String: [UInt32]] = [:]
    /// 查编码器在某个采样率、声道数下支持的码率（kbps）；测试里可以换掉。
    static var bitrateQuery: (Double, Int) -> [UInt32] = AacEncoder.availableBitratesKbps
    /// 查不到编码器支持的码率时用的码率（所有格式都支持）。
    static let fallbackBitrate: UInt32 = 64

    /// ACX / 播客的最低码率（与 Rust 导出接口的警告一致）：
    /// 44.1 / 48 kHz 下 128 kbps——更低时编码噪声让编码后的峰值超出预设要求（ExportCodecPeakTests 实测，压低限幅上限也压不住）；
    /// 24 kHz 立体声 64 kbps——48 kbps（每声道 24 kbps）编码后响度掉约 1.5 LU；24 kHz 单声道不限。
    static func minPresetBitrate(sampleRate: ExportSampleRate, channels: ExportChannels) -> UInt32 {
        if sampleRate != .hz24000 { return 128 }
        return channels == .stereo ? 64 : 0
    }

    /// 编码器在某个采样率和声道下可选的码率：候选码率里编码器支持的（例如 24 kHz 单声道只有 48、64）；
    /// 一个都不在候选里时直接用编码器给的全部码率。按格式缓存，只查一次 AudioToolbox。
    /// 查询失败（结果为空）时返回 nil，且不缓存，下次再查。
    static func encoderBitrates(sampleRate: ExportSampleRate, channels: ExportChannels) -> [UInt32]? {
        let key = "\(sampleRate.hz)-\(channels.count)"
        if let cached = bitrateCache[key] { return cached }
        let available = bitrateQuery(Double(sampleRate.hz), Int(channels.count))
        guard !available.isEmpty else { return nil }
        let candidates = candidateBitrates.filter(available.contains)
        let list = candidates.isEmpty ? available : candidates
        bitrateCache[key] = list
        return list
    }

    /// 清掉码率缓存（测试用）。
    static func resetBitrateCache() { bitrateCache = [:] }

    /// 界面上某个采样率和声道下可选的码率。查不到编码器支持的码率时只给 64 kbps。
    /// 选了 ACX / 播客时，再去掉低于 ``minPresetBitrate(sampleRate:channels:)`` 的码率。
    static func bitrates(sampleRate: ExportSampleRate, channels: ExportChannels,
                         loudness: LoudnessPreset = .standard) -> [UInt32] {
        let list = encoderBitrates(sampleRate: sampleRate, channels: channels) ?? [fallbackBitrate]
        guard loudness != .standard else { return list }
        let min = minPresetBitrate(sampleRate: sampleRate, channels: channels)
        let strict = list.filter { $0 >= min }
        return strict.isEmpty ? list : strict
    }

    /// 混音保留声像，无轨旧项目保留双单声道的响度口径。
    static func channelNote(channels: ExportChannels, loudness: LoudnessPreset) -> String {
        guard channels == .stereo else { return "" }
        let loudnessNote = loudness == .podcast
            ? "播客按整份文件测到 -16 LUFS，双单声道的每个声道比单声道低约 3 dB。"
            : "无轨项目每个声道与单声道一样响。"
        return "混音保留左右声像，纯人声和无轨项目输出双单声道。" + loudnessNote
    }

    /// M4B 章节标记上限。
    static let chapterLimit = 255

    enum Phase: Equatable {
        case form
        case running(Progress)
        case finished([ExportedFile])
        case failed(Failure)
    }

    struct Progress: Equatable {
        var fileIndex = 0
        var fileCount = 1
        var chapterDone = 0
        var chapterTotal = 0
        var phase: ExportPhase = .measuring
        var finished: [String] = []
        var bitrate: UInt32 = 64

        /// 当前章在测量时算 0，编码中算 0.3（编码事件只在开始时发一次）。
        var fraction: Double {
            guard chapterTotal > 0 else { return 0 }
            let share = phase == .encoding ? 0.3 : 0
            return min(1, (Double(chapterDone) + share) / Double(chapterTotal))
        }

        var label: String {
            let step: String = switch phase {
            case .measuring: "测量响度"
            case .encoding: "编码 AAC \(bitrate) kbps"
            case .writing: "写入章节标记与元数据"
            }
            let chapter = min(chapterDone + 1, max(chapterTotal, 1))
            let file = fileCount > 1 ? "第 \(fileIndex + 1)/\(fileCount) 个文件 · " : ""
            return phase == .writing ? "\(file)\(step)" : "\(file)第 \(chapter)/\(chapterTotal) 章 · \(step)"
        }
    }

    struct Failure: Equatable {
        var message: String
        var unready: [UnreadySegment] = []
        var unreadyTotal = 0
        /// 超过 255 章：给“改用每卷 / 每章一个文件”。
        var suggestSplit = false
        /// 放不进成品的音轨（素材缺失，或对应的句子已不在）：列出来，由用户决定是否照样导出。
        var mixIssues: [MixIssue] = []
    }

    let store: ProjectStore
    var split: ExportSplitChoice
    var selectedVolumes: Set<Int64>
    var srt = false
    var version: ExportVersionChoice = .mix
    private(set) var hasMix = false

    /// 只在范围变化时后台检查，导出时以 Rust 冻结的快照为准。
    func refreshMixAvailability() async {
        let project = store.project
        let ids = rangeChapters.map(\.id)
        let lookup = Task.detached(priority: .utility) {
            try ids.contains { id in
                try Task.checkCancellation()
                return try project.mixClips(chapterId: id).contains { !$0.settings.muted }
            }
        }
        do {
            let found = try await withTaskCancellationHandler {
                try await lookup.value
            } onCancel: {
                lookup.cancel()
            }
            guard !Task.isCancelled else { return }
            hasMix = found
        } catch {
            if !Task.isCancelled { notice = "无法读取音轨：\(CoreErrorText.message(error))" }
        }
    }

    private var versionCount: Int { version == .both && hasMix ? 2 : 1 }
    var directory: URL
    /// 按书保存的导出设置（响度预设、元数据、封面来源、码率、采样率、声道）；开始导出和关闭面板时保存。
    var settings: ExportSettings {
        didSet {
            if oldValue.cover != settings.cover { refreshCovers() }
            if oldValue.sampleRate != settings.sampleRate || oldValue.channels != settings.channels
                || oldValue.loudness != settings.loudness { fitBitrate() }
        }
    }
    /// AAC 码率（kbps），存在 `settings` 里按书保存。
    var bitrate: UInt32 {
        get { settings.bitrateKbps }
        set { settings.bitrateKbps = newValue }
    }
    /// 当前采样率和声道下可选的码率。
    var bitrates: [UInt32] {
        Self.bitrates(sampleRate: settings.sampleRate, channels: settings.channels, loudness: settings.loudness)
    }
    /// 可选的封面来源（导入时没有封面就不给“导入时的封面”，没选过图片就不给“自选图片”）。缓存，避免每次渲染都查库。
    private(set) var coverChoices: [ExportCoverChoice] = [.noCover]
    /// 当前封面来源的图片路径（预览用）；不嵌入或没有图片时为 nil。
    private(set) var coverPreviewPath: String?
    private(set) var phase: Phase = .form
    /// 导出中最近一次进度（完成后仍保留，界面和测试用）。
    private(set) var lastProgress: Progress?
    /// 表单上方的一行提示（取消后“已取消导出”）。
    var notice: String?

    @ObservationIgnored private var task: Task<Void, Never>?
    @ObservationIgnored private var token: CancelToken?

    init(store: ProjectStore, directory: URL) {
        self.store = store
        self.directory = directory
        selectedVolumes = Set(store.volumes.map(\.id))
        do {
            settings = try store.project.exportSettings()
        } catch {
            settings = ExportSettings(
                loudness: .standard,
                metadata: ExportMetadata(title: store.summary.title, author: store.summary.author ?? "",
                                         narrator: "", year: "", genre: "", description: ""),
                cover: .noCover, bitrateKbps: 64, sampleRate: .hz24000, channels: .mono)
            notice = "保存过的导出设置没读出来（\(CoreErrorText.message(error))），先用默认值"
        }
        split = !store.volumes.isEmpty && store.structure == .volumes ? .perVolume : .wholeBook
        refreshCovers()
        fitBitrate()
    }

    // MARK: - 选项派生

    var hasVolumes: Bool { !store.volumes.isEmpty }

    /// 重新查一次封面文件（初始化、选图、换封面来源时）。查不到当作没有这个来源。
    private func refreshCovers() {
        let path = { (choice: ExportCoverChoice) in (try? self.store.project.exportCoverPath(choice: choice)) ?? nil }
        coverChoices = [ExportCoverChoice.imported, .custom, .noCover].filter { $0 == .noCover || path($0) != nil }
        coverPreviewPath = path(settings.cover)
    }

    /// 当前码率在所选采样率和声道下编码器不支持时，换成最接近的可用码率并提示（一样近时取低的）。
    /// 查不到编码器支持的码率时改用 64 kbps 并提示。
    private func fitBitrate() {
        let format = "\(settings.sampleRate.title)\(settings.channels.title)"
        guard Self.encoderBitrates(sampleRate: settings.sampleRate, channels: settings.channels) != nil else {
            settings.bitrateKbps = Self.fallbackBitrate
            notice = "查不到编码器在\(format)下支持的码率，先用 \(Self.fallbackBitrate) kbps"
            return
        }
        let list = bitrates
        let old = settings.bitrateKbps
        guard !list.contains(old),
              let nearest = list.min(by: { abs(Int($0) - Int(old)) < abs(Int($1) - Int(old)) }) else { return }
        settings.bitrateKbps = nearest
        let why = Self.bitrates(sampleRate: settings.sampleRate, channels: settings.channels).contains(old)
            ? "选\(settings.loudness.title)响度时，\(format)下码率太低，编码后峰值或响度达不到要求"
            : "在\(settings.sampleRate.title)\(settings.channels.title)下编码器不支持"
        notice = "\(old) kbps \(why)，已改用 \(nearest) kbps"
    }

    /// 关闭面板时保存还没导出的改动。不合法的改动（如书名清空）不保存，保留上次的设置；导出中不保存。
    func saveDraft() {
        guard !isRunning else { return }
        do {
            settings = try store.project.saveExportSettings(settings: settings)
        } catch {
            notice = "导出设置没有保存：\(CoreErrorText.message(error))"
        }
    }

    /// 选一张 JPEG / PNG 作为封面（复制进项目包）；只改封面来源，不丢掉还没保存的其他改动。
    func chooseCover(url: URL) {
        do {
            settings.cover = try store.project.setExportCoverImage(path: url.path).cover
            refreshCovers()
            notice = nil
        } catch {
            notice = "没法使用这张图片：\(CoreErrorText.message(error))"
        }
    }
    /// 没有卷的书不显示“每卷”。
    var splits: [ExportSplitChoice] { hasVolumes ? ExportSplitChoice.allCases : [.wholeBook, .perChapter] }
    var allVolumesSelected: Bool { selectedVolumes == Set(store.volumes.map(\.id)) }

    /// 范围内要朗读的章（全选卷时含没有卷的章，与 Rust 的 volume_ids = nil 一致）。
    var rangeChapters: [ChapterInfo] {
        store.chapters.filter { c in
            guard c.narrate else { return false }
            guard hasVolumes, !allVolumesSelected else { return true }
            return c.volumeId.map(selectedVolumes.contains) ?? false
        }
    }

    var chapterCount: Int { rangeChapters.count }
    var estimatedMs: UInt64 { rangeChapters.reduce(0) { $0 + $1.estDurationMs } }

    var fileCount: Int {
        let count = switch split {
        case .wholeBook: chapterCount > 0 ? 1 : 0
        case .perChapter: chapterCount
        case .perVolume: hasVolumes ? Set(rangeChapters.map { $0.volumeId ?? -1 }).count : (chapterCount > 0 ? 1 : 0)
        }
        return count * versionCount
    }

    /// 单个 M4B 超过 255 章（整本，或每卷时某一卷）。
    var exceedsChapterLimit: Bool {
        switch split {
        case .wholeBook: return chapterCount > Self.chapterLimit
        case .perChapter: return false
        case .perVolume:
            guard hasVolumes else { return chapterCount > Self.chapterLimit }
            let counts = Dictionary(grouping: rangeChapters, by: { $0.volumeId ?? -1 }).values.map(\.count)
            return (counts.max() ?? 0) > Self.chapterLimit
        }
    }

    /// 超限时建议的拆分：有卷改每卷，没卷改每章。
    var suggestedSplit: ExportSplitChoice { hasVolumes && split != .perVolume ? .perVolume : .perChapter }

    var isRunning: Bool { if case .running = phase { true } else { false } }

    var canStart: Bool { startHint == nil && !isRunning }

    /// 不能开始的原因；能开始时为 nil。
    var startHint: String? {
        if chapterCount == 0 {
            return hasVolumes && selectedVolumes.isEmpty ? "请至少选一卷" : "所选范围里没有要朗读的章"
        }
        if exceedsChapterLimit {
            return "一个 M4B 最多 \(Self.chapterLimit) 个章节标记，请改用“\(suggestedSplit.title)”或缩小范围"
        }
        return nil
    }

    // MARK: - 导出

    /// `acceptMixIssues`：用户看过放不进成品的音轨清单后仍要导出，这些音轨静音，人声照常。
    func start(acceptMixIssues: Bool = false) {
        guard canStart else { return }
        notice = nil
        do {
            settings = try store.project.saveExportSettings(settings: settings)
        } catch {
            phase = .failed(Failure(message: "导出设置有误：\(CoreErrorText.message(error))"))
            return
        }
        do {
            try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        } catch {
            phase = .failed(Failure(message: "没法创建输出目录：\(error.localizedDescription)"))
            return
        }
        let options = ExportOptions(split: split.ffi, volumeIds: allVolumesSelected ? nil : Array(selectedVolumes).sorted(),
                                    outDir: directory.path, bitrateKbps: bitrate, srt: srt,
                                    acceptMixIssues: acceptMixIssues)
        let progress = Progress(fileCount: max(fileCount, 1), chapterTotal: chapterCount * versionCount, bitrate: bitrate)
        lastProgress = progress
        phase = .running(progress)
        let token = CancelToken()
        self.token = token
        let listener = ExportListenerBridge(controller: self)
        let project = store.project
        let choice = version
        task = Task {
            do {
                let files = try await withTaskCancellationHandler {
                    try await project.exportVersions(
                        options: options, includeMix: choice != .voice, includeVoice: choice != .mix,
                        encoder: AacFrameEncoderAdapter(), listener: listener, cancel: token)
                } onCancel: {
                    token.cancel()
                }
                // 进度回调经主线程任务转发，可能晚于这里到达：收尾以返回值为准
                self.lastProgress?.phase = .writing
                self.lastProgress?.finished = files.map { URL(fileURLWithPath: $0.path).lastPathComponent }
                self.phase = .finished(files)
            } catch {
                self.finish(with: error)
            }
        }
    }

    /// 取消导出（关闭面板时也调）：Rust 在块之间停下，删掉正在写的文件。
    func cancel() {
        token?.cancel()
        task?.cancel()
    }

    func backToForm() {
        guard !isRunning else { return }
        phase = .form
    }

    /// 超限报错里的“改用每卷 / 每章一个文件”。
    func applySuggestedSplit() {
        split = suggestedSplit
        backToForm()
    }

    /// 只给界面冒烟截图用：直接显示某个状态。
    func preview(_ phase: Phase) {
        self.phase = phase
        if case .running(let p) = phase { lastProgress = p }
    }

    // MARK: - 回调（主线程）

    func progressed(_ p: ExportProgress) {
        guard case .running(var current) = phase else { return }
        current.fileIndex = Int(p.fileIndex)
        current.fileCount = Int(p.fileCount)
        current.chapterDone = Int(p.chapterDone)
        current.chapterTotal = Int(p.chapterTotal)
        current.phase = p.phase
        lastProgress = current
        phase = .running(current)
    }

    func fileFinished(_ file: ExportedFile) {
        guard case .running(var current) = phase else { return }
        current.finished.append(URL(fileURLWithPath: file.path).lastPathComponent)
        lastProgress = current
        phase = .running(current)
    }

    private func finish(with error: Error) {
        let written = lastProgress?.finished.count ?? 0
        switch error {
        case ExportError.Cancelled:
            phase = .form
            notice = written > 0 ? "已取消导出，已写好的 \(written) 个文件留在输出目录" : "已取消导出"
        case let ExportError.NotReady(_, segments, total):
            phase = .failed(Failure(message: "还有 \(total) 句没有合成好（未合成或合成失败），合成完再导出。",
                                    unready: segments, unreadyTotal: Int(total)))
        case let ExportError.TooManyChapters(message):
            phase = .failed(Failure(message: message, suggestSplit: true))
        case let ExportError.MixIssues(message, issues):
            phase = .failed(Failure(message: message, mixIssues: issues))
        default:
            phase = .failed(Failure(message: "导出失败：\(CoreErrorText.message(error))"))
        }
    }
}

/// Rust 在后台线程回调导出进度，转到主线程交给 ExportController。
final class ExportListenerBridge: ExportListener, @unchecked Sendable {
    private weak var controller: ExportController?

    @MainActor init(controller: ExportController) { self.controller = controller }

    func onProgress(progress: ExportProgress) {
        Task { @MainActor [weak self] in self?.controller?.progressed(progress) }
    }

    func onFileFinished(file: ExportedFile) {
        Task { @MainActor [weak self] in self?.controller?.fileFinished(file) }
    }
}
