// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation
import Observation

/// 一本书的选角任务：开始 / 暂停 / 续跑、进度与最近台词、审核（新角色、合并建议）与应用。
/// CastingRunner 的事件在选角线程上来，按顺序派发到主线程处理。
@Observable
@MainActor
final class CastingStore {
    enum Phase: Equatable {
        case idle, running
        /// 已暂停（用户暂停、网络错误……）；原因为中文。
        case paused(String?)
        case review
    }

    let store: ProjectStore
    let dossier: DossierStore
    private(set) var phase: Phase = .idle
    private(set) var done: UInt32 = 0
    private(set) var total: UInt32 = 0
    private(set) var recent: [RecentLine] = []
    private(set) var engineLabel = ""
    /// 已跑过却改了正文、或新打开了朗读，需要重新选角的章（按书中顺序）。只在暂停 / 待审核时有意义。
    private(set) var redoChapters: [Int64] = []
    private(set) var review: CastingReview? {
        didSet {
            sorted = ReviewRows(review, chapters: store.chapters)
            rebuildLibrary()
        }
    }
    /// 审核角色的索引，只在读到新结果时算一次。
    private(set) var sorted = ReviewRows(nil, chapters: [])
    /// 本书角色库的内容：角色或审核结果变了才重排。
    private(set) var library = CastLibrary(characters: [])

    func rebuildLibrary() {
        library = CastLibrary(characters: store.characters, review: review?.characters ?? [])
    }

    struct PreviewKey: Equatable {
        let chapter: Int64?
        let phase: Phase
        let batches: UInt32
        let stale: Bool
    }

    var previewKey: PreviewKey {
        let chapter = store.selectedChapterID
        return PreviewKey(chapter: chapter, phase: phase, batches: done,
                          stale: chapter.map(redoChapters.contains) ?? false)
    }

    private(set) var draftChapter: Int64?
    private(set) var draftSpeakers: [Int64: String] = [:]

    /// 只读取当前章。切章或放弃选角后，迟到的查询结果不能覆盖新的正文。
    func refreshPreview() async {
        let key = previewKey
        let run = generation
        guard let chapter = key.chapter, key.phase != .idle, !key.stale, !closed else {
            draftSpeakers = [:]
            draftChapter = nil
            return
        }
        let project = store.project
        do {
            let names = try await Task.detached { try project.draftSpeakers(chapterId: chapter) }.value
            guard !closed, !Task.isCancelled, run == generation, key == previewKey else { return }
            draftChapter = chapter
            draftSpeakers = names
        } catch {
            if !Task.isCancelled, run == generation, key == previewKey { self.error = CoreErrorText.message(error) }
        }
    }

    func previewSpeaker(_ line: SegmentInfo) -> String? {
        guard !line.speakerLocked, phase != .idle, line.chapterId == draftChapter,
              line.chapterId == store.selectedChapterID, !redoChapters.contains(line.chapterId) else { return nil }
        if let corrected = corrections[line.id] { return corrected }
        guard var name = draftSpeakers[line.id], !rejected.contains(name) else { return nil }
        var seen = Set<String>()
        while seen.insert(name).inserted, let into = mergedInto[name] {
            name = into
        }
        return name
    }

    var chapterOnly = false
    var reviewConflicts = false
    private var taskScope: CastingScope?
    var canResume: Bool {
        if case .paused = phase { return !closed }
        return phase == .review && !redoChapters.isEmpty && !applying && !closed
    }

    func canRerun(_ id: Int64) -> Bool {
        guard !closed, !applying, phase == .review, redoChapters.isEmpty,
              let chapter = store.chapters.first(where: { $0.id == id }) else { return false }
        switch taskScope {
        case .book: return chapter.narrate
        case .chapters(let ids): return ids.contains(id)
        case nil: return false
        }
    }

    func rerun(_ id: Int64, engine: any LlmEngine, label: String) async {
        guard canRerun(id), let scope = taskScope else { return }
        let invalid = Set(risks.filter { $0.chapterId == id }.flatMap(\.segmentIds))
        let draft = await store.write { try $0.draftSpeakers(chapterId: id) }
        guard canRerun(id), let draft else { return }
        corrections = corrections.filter { !invalid.contains($0.key) && draft[$0.key] == nil }
        previousSwap = nil
        await launch(label: label, secondsPerBatch: CastingEndpoint.secondsPerBatch) { project, listener in
            try CastingRunner.rerunChapter(project: project, engine: engine, engineLabel: label, listener: listener,
                                           expected: scope, chapterId: id)
        }
        await reloadEngineLabel()
    }

    /// 续跑时换过模型：核心把任务的引擎标签记成“原模型 ＋ 新模型”。
    var displayEngine: String {
        engineLabel.replacingOccurrences(of: #" \[[0-9a-f]{24}\]"#, with: "", options: .regularExpression)
    }
    var mixesModels: Bool { engineLabel.contains(Self.modelJoiner) }
    static let modelJoiner = "＋"

    /// 选角面板上关于改过正文或新开朗读的章的说明；没有这类章时为 nil。
    var redoNotice: String? {
        guard !redoChapters.isEmpty else { return nil }
        let head = "有 \(redoChapters.count) 章改过正文或新开了朗读，需要重新选角。"
        switch phase {
        case .paused: return head + "续跑时会自动补跑这些章"
        case .review: return head + "请先补选这些章，再统一审核应用"
        case .idle, .running: return nil
        }
    }

    private(set) var risks: [CastingRisk] = [] { didSet { recommended = risks.filter { !$0.minor } } }
    /// 建议核对的疑点。其余的不看也行，直接应用即可。
    private(set) var recommended: [CastingRisk] = []
    private(set) var corrections: [Int64: String] = [:]
    /// 用户在审核时自己加的角色；没有台词改给它就自动去掉，应用时才真正建进书里。
    private(set) var added: [NewCharacter] = []
    /// 审核时实际试听过的声音。之后声音库变了也照样配它。
    private(set) var heard: [String: String] = [:]
    private(set) var metrics: CastingMetrics?
    private(set) var batches: [CastingBatchMetrics] = []
    private(set) var reviewVersion: Int64?
    private(set) var prohibited: Set<MergeSuggestion> = []
    private(set) var previousSwap: ([Int64: String], Set<MergeSuggestion>)?
    private(set) var previewChapter: Int64?
    private(set) var reviewDuration: Duration?
    private var reviewBegan: ContinuousClock.Instant?
    private var castingBegan: ContinuousClock.Instant?
    private(set) var sceneWait: Duration?

    func heardScene() {
        if let castingBegan, sceneWait == nil {
            sceneWait = castingBegan.duration(to: .now)
            metrics?.firstSceneAudibleMs = Self.ms(sceneWait)
        }
    }

    private static func ms(_ duration: Duration?) -> UInt64? {
        guard let c = duration?.components else { return nil }
        return UInt64(max(0, c.seconds * 1000 + c.attoseconds / 1_000_000_000_000_000))
    }

    func chapterReady(_ id: Int64) {
        guard let castingBegan, previewChapter == id, metrics?.firstChapterAudibleMs == nil else { return }
        metrics?.firstChapterAudibleMs = Self.ms(castingBegan.duration(to: .now))
    }
    private(set) var applying = false
    @ObservationIgnored private var generation = 0
    @ObservationIgnored private var reviewRead = 0
    /// 审核时不要的新角色（名字）。
    var rejected: Set<String> = []
    /// 审核时接受的合并建议。
    var acceptedMerges: Set<MergeSuggestion> = [] {
        didSet { mergedInto = Dictionary(acceptedMerges.map { ($0.from, $0.into) }, uniquingKeysWith: { a, _ in a }) }
    }
    /// 已接受的合并：并走的名字 → 去向。
    private(set) var mergedInto: [String: String] = [:]
    /// 纠正说话人时连带取消了已勾选的合并：审核面板上说明原因。
    private(set) var mergeNotice: String?
    var error: String?
    private(set) var lastApplied: ApplyCastingResult?

    /// 选角开始 / 结束时通知（暂停、继续渲染器）。true = 开始跑。
    @ObservationIgnored var onActiveChanged: ((Bool) -> Void)?
    /// 选角真正调用 LLM 之前等它做完（等渲染器在飞的句子合成完，免得刚合成的句子随选角结果过时）。
    @ObservationIgnored var beforeRun: (@MainActor () async -> Void)?
    /// 打开书时读到“进行中”但不是本窗口启动的（另一个窗口正在选角）：只显示文字，按钮不可用。
    private(set) var runningElsewhere = false
    @ObservationIgnored private var runner: CastingRunner?
    /// 显示“运行中”但任务还没建好时点了暂停：任务建好后补发。
    @ObservationIgnored private var pendingPause = false
    /// 书已关：等清空期间关书或换书时，启动作废。
    @ObservationIgnored private var closed = false
    /// 运行中的附加说明（例如等合成中的句子超时，选角照常开始）。
    var notice: String?
    @ObservationIgnored private var startedAt: ContinuousClock.Instant?
    @ObservationIgnored private var batchesAtStart: UInt32 = 0
    @ObservationIgnored private var secondsPerBatch: Double = 10

    init(store: ProjectStore) {
        self.store = store
        dossier = DossierStore(store: store)
        store.onChapterReady = { [weak self] chapter in self?.chapterReady(chapter) }
        dossier.onEdited = { [weak self] in await self?.refreshAfterDossierEdit() }
        dossier.onRenamed = { [weak self] old, new in self?.carryDecisions(from: old, to: new) }
    }

    var isRunning: Bool { phase == .running }
    var fraction: Double { total == 0 ? 0 : Double(done) / Double(total) }

    /// 预计剩余：跑过的批按实测平均，还没跑完第一批时按引擎的粗略每批耗时。
    var remaining: Duration? {
        guard phase == .running, total > done else { return nil }
        let left = Double(total - done)
        if let startedAt, done > batchesAtStart {
            let elapsed = ContinuousClock.now - startedAt
            let per = Double(elapsed.components.seconds) / Double(done - batchesAtStart)
            return .seconds(per * left)
        }
        return total > 0 ? .seconds(secondsPerBatch * left) : nil
    }

    /// 审核里的决定按名字记，在“全书人物”里改名后跟着换成新名字。
    private func carryDecisions(from old: String, to new: String) {
        let name = { (n: String) in n == old ? new : n }
        let merges = { (set: Set<MergeSuggestion>) in
            Set(set.map { MergeSuggestion(from: name($0.from), into: name($0.into)) })
        }
        rejected = Set(rejected.map(name))
        acceptedMerges = merges(acceptedMerges)
        prohibited = merges(prohibited)
        corrections = corrections.mapValues(name)
        heard = Dictionary(heard.map { (name($0.key), $0.value) }) { $1 }
        previousSwap = nil
    }

    /// 档案里改名、合并后，审核列表和正文预览跟着换。
    private func refreshAfterDossierEdit() async {
        if phase == .review { await loadReview() }
        await refreshPreview()
    }

    /// 打开书时读任务状态：待审核 / 暂停时读审核内容（App 崩溃遗留的“进行中”读成暂停）。
    func load() async {
        let project = store.project
        await dossier.load()
        do {
            let job = try await Task.detached { try project.castingJob() }.value
            guard let job else {
                phase = .idle
                return
            }
            taskScope = job.scope
            engineLabel = job.engineLabel
            switch job.state {
            case .running:
                phase = .running
                runningElsewhere = runner == nil
            case .paused: phase = .paused(job.error)
            case .pendingReview: phase = .review
            }
            if phase == .review { await loadReview() } else { await refreshRedoChapters() }
        } catch {
            self.error = CoreErrorText.message(error)
        }
    }

    // MARK: - 运行

    func start(engine: any LlmEngine, label: String, secondsPerBatch: Double, scope: CastingScope = .book) async {
        guard phase == .idle, !closed else { return }
        taskScope = scope
        let review = reviewConflicts
        await launch(label: label, secondsPerBatch: secondsPerBatch / Double(max(1, engine.parallel()))) { project, listener in
            try CastingRunner.startWithReview(project: project, scope: scope, engine: engine, engineLabel: label,
                                              listener: listener, review: review)
        }
    }

    /// 沿用原任务与授权范围，续跑或补选待审核时改过的章。
    func resume(engine: any LlmEngine, label: String, secondsPerBatch: Double) async {
        guard canResume else { return }
        guard let taskScope else { error = "无法读取任务范围，请放弃并重新选角"; return }
        await launch(label: label, secondsPerBatch: secondsPerBatch / Double(max(1, engine.parallel()))) { project, listener in
            try CastingRunner.resumeLabeled(project: project, engine: engine, engineLabel: label,
                                            listener: listener, expected: taskScope)
        }
        // 核心可能把标签合成“原模型 ＋ 新模型”：以任务里记下的为准
        await reloadEngineLabel()
    }

    private func reloadEngineLabel() async {
        let project = store.project
        let run = generation
        let job = try? await Task.detached { () throws -> CastingJobInfo? in try project.castingJob() }.value
        guard let job = job ?? nil, run == generation, !closed, !job.engineLabel.isEmpty else { return }
        engineLabel = job.engineLabel
    }

    /// 暂停时重读待补选章，待审核时连同角色、风险和纠正一起刷新。
    func refreshRedoChapters() async {
        switch phase {
        case .review:
            await loadReview()
            return
        case .paused: break
        case .idle, .running: return
        }
        let project = store.project
        let run = generation
        do {
            let ids = try await Task.detached { try project.castingRedoChapters() }.value
            guard run == generation, !closed else { return }
            redoChapters = ids
        } catch {
            guard run == generation, !closed else { return }
            self.error = CoreErrorText.message(error)
        }
    }

    private func launch(label: String, secondsPerBatch: Double,
                        make: @escaping @Sendable (Project, CastingListener) throws -> CastingRunner) async {
        guard runner == nil, phase != .running else { return }
        error = nil
        generation += 1
        let run = generation
        let bridge = CastingBridge { [weak self] event in
            guard let self, !self.closed, self.generation == run else { return }
            self.handle(event)
        }
        let project = store.project
        let previous = phase
        // 先置“运行中”再建任务：等待期间主线程可能已经处理了任务的终态事件
        engineLabel = label
        self.secondsPerBatch = secondsPerBatch
        startedAt = .now
        batchesAtStart = done
        recent = []
        // 补选期间保留未改章节的审核选择。新结果到达时再按有效台词过滤。
        if previous == .idle {
            castingBegan = .now
            sceneWait = nil
            previewChapter = nil
            reviewDuration = nil
            reviewBegan = nil
            review = nil
            risks = []
            corrections = [:]
            added = []
        }
        metrics = nil
        batches = []
        phase = .running
        runningElsewhere = false
        pendingPause = false
        notice = nil
        onActiveChanged?(true)
        await beforeRun?()
        guard phase == .running, !closed else { return }
        do {
            let made = try await Task.detached { try make(project, bridge) }.value
            if phase == .running, !closed, generation == run {
                runner = made
                if pendingPause { made.pause() }
                pendingPause = false
            } else {
                if !closed, generation == run {
                    metrics = made.metrics()
                    batches = made.batchMetrics()
                }
                Task.detached { await made.shutdown() }
            }
        } catch {
            self.error = CoreErrorText.message(error)
            phase = previous
            onActiveChanged?(false)
        }
    }

    func pause() {
        if let runner {
            runner.pause()
        } else if phase == .running {
            pendingPause = true
        }
    }

    /// 运行中：取消（清空草稿）；暂停 / 待审核：放弃任务。
    func cancel() async {
        guard !applying else { return }
        if let runner {
            runner.cancel()
            return
        }
        let project = store.project
        do {
            try await Task.detached { try project.discardCasting() }.value
            reset()
            await dossier.settle()
            // 暂停 / 待审核时放弃：告诉外面选角结束了（多人导入在等它，要照常合成）
            onActiveChanged?(false)
        } catch {
            self.error = CoreErrorText.message(error)
        }
    }

    func handle(_ event: CastingEvent) {
        switch event {
        case let .dossier(d, t, people):
            dossier.progress(done: d, total: t, people: people)
            // 判台词的剩余时间从第一步结束时算起
            startedAt = .now
        case let .progress(d, t, lines):
            dossier.endStep()
            done = d
            total = t
            recent = Array(lines.suffix(5))
        case let .paused(reason):
            phase = .paused(reason)
            dossier.endStep()
            finishRunner()
            Task { await refreshRedoChapters() }
        case .readyForReview:
            dossier.endStep()
            let run = generation
            Task {
                guard run == generation, !closed else { return }
                await loadReview()
                guard run == generation, !closed else { return }
                phase = .review
                finishRunner()
            }
        case .cancelled:
            reset()
            dossier.endStep()
            finishRunner()
            Task { await dossier.settle() }
        }
    }

    private func finishRunner() {
        if let r = runner {
            metrics = r.metrics()
            batches = r.batchMetrics()
            runner = nil
            Task.detached { await r.shutdown() }
        }
        onActiveChanged?(false)
    }

    private func reset() {
        generation += 1
        draftChapter = nil
        draftSpeakers = [:]
        risks = []
        corrections = [:]
        added = []
        heard = [:]
        metrics = nil
        error = nil
        taskScope = nil
        phase = .idle
        done = 0
        total = 0
        recent = []
        review = nil
        rejected = []
        acceptedMerges = []
        prohibited = []
        previousSwap = nil
        reviewVersion = nil
        reviewBegan = nil
        mergeNotice = nil
        redoChapters = []
    }

    /// 关闭项目前：停掉运行中的任务（记为已暂停，下次可续跑）。还在等渲染器清空、任务没建好时，
    /// 让启动作废，并断开对 AppModel 的回调（之后的渲染器属于别的书）。
    func shutdown() async {
        closed = true
        onActiveChanged = nil
        beforeRun = nil
        if runner == nil, phase == .running, !runningElsewhere { phase = .paused(nil) }
        guard let r = runner else { return }
        runner = nil
        await r.shutdown()
    }

    // MARK: - 审核

    func loadReview() async {
        reviewRead += 1
        let read = reviewRead
        let project = store.project
        let run = generation
        do {
            let (fresh, issues, redo, version) = try await Task.detached {
                let version = try project.reviewVersion()
                let result = (try project.castingReview(), try project.castingRisks(), try project.castingRedoChapters(), version)
                guard try project.reviewVersion() == version else { throw ReviewConflict() }
                return result
            }.value
            guard read == reviewRead, run == generation, !closed else { return }
            let versionChanged = reviewVersion != version
            if versionChanged { previousSwap = nil }
            reviewVersion = version
            if reviewBegan == nil { reviewBegan = .now }
            redoChapters = redo
            review = fresh
            if versionChanged && !corrections.isEmpty {
                // 别的窗口可能在两次刷新之间改章并完成补选，句子 ID 没变也不能复用旧纠正。
                let previous = Dictionary(risks.map { ($0.chapterId, $0.chapterEpoch) },
                                          uniquingKeysWith: { first, _ in first })
                let invalid = Set(redo)
                let unchanged = issues.filter { !invalid.contains($0.chapterId) && previous[$0.chapterId] == $0.chapterEpoch }
                let ids = Set(unchanged.flatMap(\.segmentIds))
                corrections = corrections.filter { ids.contains($0.key) }
            }
            risks = issues
            let names = Set(fresh.characters.map(\.name))
            // 补选后识别出了同名角色：纠正直接归到它
            added = added.filter { !names.contains($0.name) }
            dropUnusedAdded()
            rejected = rejected.intersection(names)
            prohibited = prohibited.intersection(fresh.mergeSuggestions)
            let shared = TemporaryRoles.merges(fresh.characters)
            acceptedMerges = acceptedMerges.intersection(shared.union(fresh.mergeSuggestions)).subtracting(prohibited)
        } catch {
            guard read == reviewRead, run == generation, !closed else { return }
            self.error = CoreErrorText.message(error)
        }
    }

    /// 审核角色的显示名（内部键 → displayName）。
    var reviewNames: ReviewNames { sorted.names }

    var availableSpeakers: [String] {
        let existing = store.characters.filter { !$0.isNarrator }.map(\.name)
        return Set(existing + (review?.characters.map(\.name) ?? [])).subtracting(rejected)
            .union(added.map(\.name)).sorted()
    }

    /// 疑点里可选的说话人：台词多的在前，同名的临时称呼标出在哪一章。
    func speakerChoices() -> [NameChoice] {
        let lines = Dictionary((review?.characters ?? []).map { ($0.name, $0.lineCount) }, uniquingKeysWith: { a, _ in a })
        let names = reviewNames
        return availableSpeakers.sorted { (lines[$0] ?? 0) > (lines[$1] ?? 0) }.map { key in
            let count = lines[key].map { "\($0) 句" } ?? ""
            return NameChoice(id: key, name: names(key),
                              detail: [names.place(key) ?? "", count].filter { !$0.isEmpty }.joined(separator: " · "))
        }
    }

    func isSpeaker(_ name: String) -> Bool {
        !rejected.contains(name)
            && (sorted.byName[name] != nil || added.contains { $0.name == name }
                || store.characters.contains { !$0.isNarrator && $0.name == name })
    }

    /// 新增一个自己取名的角色，并把这处疑点改给它。返回没加成的原因；nil 表示已加上。
    func addSpeaker(_ name: String, gender: Gender, age: AgeGroup, for risk: CastingRisk) async -> String? {
        guard phase == .review, !applying else { return "现在不能改，请稍后再试" }
        let project = store.project
        let run = generation
        do {
            let checked = try await Task.detached { try project.checkNewCharacter(name: name) }.value
            guard run == generation, phase == .review, !applying, !closed, risks.contains(risk) else {
                return "审核内容已变化，请重新核对"
            }
            guard !added.contains(where: { $0.name.lowercased() == checked.lowercased() }) else {
                return "已经加过“\(checked)”，请直接在菜单里选择"
            }
            added.append(NewCharacter(name: checked, gender: gender, age: age))
            correct(risk, to: checked)
            return nil
        } catch {
            return CoreErrorText.message(error)
        }
    }

    /// 改给这个新增角色的台词句数。
    func addedLineCount(_ name: String) -> Int { corrections.values.count { $0 == name } }

    private func dropUnusedAdded() {
        let used = Set(corrections.values)
        added = added.filter { used.contains($0.name) }
    }

    /// 把一组台词纠正给 name。台词改给 X 之后 X 就不能再并进别的角色（否则纠正白做），
    /// 所以已勾选的“X 并进 Y”会被取消，并在审核面板上明确说明。
    private struct ReviewConflict: LocalizedError {
        var errorDescription: String? { "审核内容已变化，请重新加载。" }
    }

    func stageSwap(_ changes: [Int64: String], version: Int64) {
        guard !applying, phase == .review, reviewVersion == version, !changes.isEmpty,
              Set(changes.values).isSubset(of: Set(availableSpeakers)),
              Set(changes.keys).isDisjoint(with: corrections.keys) else { return }
        previousSwap = (corrections, acceptedMerges)
        corrections.merge(changes) { original, _ in original }
        let targets = Set(changes.values)
        acceptedMerges = acceptedMerges.filter { !targets.contains($0.from) }
    }

    func undoSwap() {
        guard !applying, let previousSwap else { return }
        (corrections, acceptedMerges) = previousSwap
        self.previousSwap = nil
    }

    func toggleProhibition(_ proposal: MergeSuggestion) {
        guard !applying else { return }
        previousSwap = nil
        if prohibited.remove(proposal) == nil {
            prohibited.insert(proposal)
            acceptedMerges.remove(proposal)
        }
    }

    func correct(_ risk: CastingRisk, to name: String?) {
        guard !applying, name.map(isSpeaker) ?? true else { return }
        previousSwap = nil
        mergeNotice = nil
        if let name {
            let dropped = acceptedMerges.filter { $0.from == name }
            acceptedMerges = acceptedMerges.subtracting(dropped)
            let targets = dropped.map { "“\(reviewNames($0.into))”" }.sorted().joined(separator: "、")
            if !dropped.isEmpty { mergeNotice = "已取消“\(reviewNames(name))”并入\(targets)的合并，因为你把台词改给了“\(reviewNames(name))”" }
        }
        for id in risk.segmentIds { corrections[id] = name }
        dropUnusedAdded()
    }

    func locate(_ risk: CastingRisk) async {
        guard let id = risk.segmentIds.first else { return }
        if store.selectedChapterID != risk.chapterId { await store.selectChapter(risk.chapterId) }
        guard await store.ensureLoaded(id), store.selectedChapterID == risk.chapterId else { return }
        store.selectedSegmentID = id
        store.scrollRequest = id
    }

    func toggleReject(_ name: String) {
        previousSwap = nil
        if rejected.remove(name) != nil { return }
        guard !corrections.values.contains(name) else {
            error = "请先撤销指向“\(name)”的人工纠正"
            return
        }
        rejected.insert(name)
        acceptedMerges = acceptedMerges.filter { $0.from != name && $0.into != name }
    }

    func toggleMerge(_ m: MergeSuggestion) {
        mergeNotice = nil
        guard !prohibited.contains(m) else { return }
        previousSwap = nil
        if acceptedMerges.remove(m) != nil { return }
        guard !rejected.contains(m.from), !rejected.contains(m.into) else { return }
        guard !corrections.values.contains(m.from) else {
            error = "请先撤销指向“\(m.from)”的人工纠正"
            return
        }
        acceptedMerges = acceptedMerges.filter { $0.from != m.from }
        acceptedMerges.insert(m)
    }

    /// 同名的临时称呼已合用一个角色。
    var sharesTitles: Bool {
        let shared = sorted.shared
        return !shared.isEmpty && shared.isSubset(of: acceptedMerges)
    }

    /// 一键让同名的临时称呼合用一个角色，或恢复每场各算一个。
    func toggleSharedTitles() {
        guard !applying else { return }
        previousSwap = nil
        mergeNotice = nil
        let shared = sorted.shared
        if sharesTitles {
            acceptedMerges.subtract(shared)
        } else {
            acceptedMerges = sharing(acceptedMerges)
        }
    }

    /// 在 `merges` 上加入同名称呼的合并；同一个 from 只留一个去向，并避免成环。
    private func sharing(_ merges: Set<MergeSuggestion>) -> Set<MergeSuggestion> {
        let fixed = Set(corrections.values).union(rejected)
        let shared = sorted.shared.filter { !fixed.contains($0.from) && !rejected.contains($0.into) }
        let moved = Set(shared.map(\.from)), kept = Set(shared.map(\.into))
        return merges.filter { !moved.contains($0.from) && !(kept.contains($0.from) && moved.contains($0.into)) }.union(shared)
    }

    /// 一键应用跳过多个目标、成环、证据不足（化名、双重身份等）的建议，避免集合遍历顺序决定去向。
    var safeMerges: Set<MergeSuggestion> {
        let doubtful = Set(review?.doubtfulMerges ?? [])
        let groups = Dictionary(grouping: (review?.mergeSuggestions ?? []).filter { !doubtful.contains($0) }, by: \.from)
        let protected = Set(corrections.values)
        let unique = groups.filter { !protected.contains($0.key) }
            .compactMapValues { $0.count == 1 ? $0.first : nil }
        return Set(unique.values.filter { proposal in
            guard !prohibited.contains(proposal) else { return false }
            var seen = Set<String>()
            var name = proposal.from
            while let next = unique[name] {
                guard seen.insert(name).inserted else { return false }
                name = next.into
            }
            return true
        })
    }

    func hear(_ voices: [String: String]) {
        guard phase == .review else { return }
        heard.merge(voices) { $1 }
    }

    func acceptAll() {
        previousSwap = nil
        let share = sharesTitles
        // 证据不足的建议只保留用户自己勾选的
        let chosen = acceptedMerges.intersection(review?.doubtfulMerges ?? [])
        rejected = []
        let targets = Set(chosen.map(\.from))
        acceptedMerges = safeMerges.filter { !targets.contains($0.from) }.union(chosen)
        if share { acceptedMerges = sharing(acceptedMerges) }
    }

    /// 应用审核结果：建角色、改说话人与情绪、给没有声音的角色配声音；书切到多人模式。
    func apply(vault: VoiceVault = .shared) async -> Bool {
        guard !applying, phase == .review, review != nil, let version = reviewVersion, redoChapters.isEmpty else { return false }
        applying = true
        defer { applying = false }
        let changes = corrections
        let decision = CastingDecision(rejectedCharacters: Array(rejected).sorted(),
                                       acceptedMerges: Array(acceptedMerges), addedCharacters: added)
        let language = store.summary.language
        // 把审核时试听的声音一起交给核心，听到的就是配上的
        let heard = auditionVoices(for: (review?.characters.map(\.name) ?? []) + added.map(\.name))
        let project = store.project
        do {
            lastApplied = try await Task.detached {
                let voices = VoiceCatalog.assignable(try vault.list(), language: language)
                return try project.applyCloneReview(decision: decision, corrections: changes,
                                                    version: version, voices: voices, preferred: heard)
            }.value
            let finished = metrics
            reviewDuration = reviewBegan?.duration(to: .now)
            let chapters = store.chapters.filter { $0.narrate }
            if case .chapters(let ids) = taskScope {
                previewChapter = chapters.first { ids.contains($0.id) }?.id
            } else { previewChapter = chapters.first?.id }
            reset()
            metrics = finished
            await dossier.settle()
            return true
        } catch {
            self.error = CoreErrorText.message(error)
            // 另一窗口可能刚改过正文，刷新可用的补选入口。
            await loadReview()
            return false
        }
    }
}

/// 选角线程 → 主线程：按到达顺序派发（DispatchQueue.main 保序）。
final class CastingBridge: CastingListener, @unchecked Sendable {
    private let sink: @MainActor (CastingEvent) -> Void

    init(sink: @escaping @MainActor (CastingEvent) -> Void) { self.sink = sink }

    func onEvent(event: CastingEvent) {
        let sink = sink
        DispatchQueue.main.async { MainActor.assumeIsolated { sink(event) } }
    }
}
