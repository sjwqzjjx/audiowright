// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation
import Observation

/// 全书角色档案：第一步“认识全书人物”的进度，以及查看和修改。
/// 选角运行、暂停、待审核时都能改；工程里的角色等任务结束后由核心写入。
@Observable
@MainActor
final class DossierStore {
    /// 第一步的进度；total 为 0 表示正在本机扫描。
    struct Step: Equatable {
        var done: UInt32
        var total: UInt32
        var people: UInt32
        var fraction: Double { total == 0 ? 0 : Double(done) / Double(total) }
    }

    /// 拆开或标记后，台词可能要重选的章。只提示，不自动重选。
    struct Affected: Equatable {
        let name: String
        let chapters: [Int64]
    }

    enum RenameResult: Equatable {
        case renamed
        /// 名字已经属于另一个人；没有编号时只能换个名字。
        case taken(id: Int64?, name: String)
        case failed(String)
    }

    /// 第一次请求还没回来时按这个粗略估计每次耗时。
    static let secondsPerCall: Double = 15
    static let firstRunNote = "首次选角会先认识全书人物，会把全书中与人物有关的片段发给选角接口；之后选其他章不再重复。"
    static let leftoverNote = "有角色牵涉的台词太多，合并后无法撤销，没有自动合并；请在“本书角色库”里改名并确认合并。"

    let store: ProjectStore
    private(set) var ready = false
    private(set) var people: [CastingPerson] = []
    private(set) var hints: [PersonHint] = []
    /// 正在认识全书人物；nil 表示没在进行。
    private(set) var step: Step?
    private(set) var affected: Affected?
    private(set) var busy = false
    var error: String?
    var notice: String?
    /// 档案改过，审核列表、预览里的名字要重读。
    @ObservationIgnored var onEdited: (() async -> Void)?
    /// 改名成功（旧名，新名）：审核里按名字记的决定要跟着换。
    @ObservationIgnored var onRenamed: ((String, String) -> Void)?
    @ObservationIgnored private var stepBegan: ContinuousClock.Instant?
    @ObservationIgnored private var reads = 0

    init(store: ProjectStore) { self.store = store }

    // MARK: - 进度

    func progress(done: UInt32, total: UInt32, people: UInt32) {
        if step == nil || (step?.total == 0 && total > 0) { stepBegan = .now }
        step = Step(done: done, total: total, people: people)
    }

    func endStep() {
        guard step != nil else { return }
        step = nil
        stepBegan = nil
        Task { await load() }
    }

    /// 只估第一步，不把判台词的时间算进来。
    var remaining: Duration? {
        guard let step, step.total > step.done else { return nil }
        let left = Double(step.total - step.done)
        guard step.done > 0, let stepBegan else { return .seconds(Self.secondsPerCall * left) }
        let elapsed = ContinuousClock.now - stepBegan
        return .seconds(Double(elapsed.components.seconds) / Double(step.done) * left)
    }

    // MARK: - 查看

    func load() async {
        reads += 1
        let read = reads
        let project = store.project, fallback = store.voiceID
        do {
            let fresh = try await Task.detached {
                let now = try project.castingDossier()
                guard now.ready else { return now }
                // 角色库里刚改名、合并或撤销过的，先与档案核对；有任务时核心什么都不做
                _ = try project.settleCastingPeople(voiceIdDefault: fallback)
                return try project.castingDossier()
            }.value
            guard read == reads else { return }
            ready = fresh.ready
            people = fresh.people.sorted { ($0.mentions, $1.name) > ($1.mentions, $0.name) }
            hints = fresh.hints
        } catch {
            guard read == reads else { return }
            self.error = CoreErrorText.message(error)
        }
    }

    /// 选角应用或放弃后，把任务期间的修改写进工程。
    func settle() async {
        let project = store.project, fallback = store.voiceID
        do {
            let left = try await Task.detached { try project.settleCastingPeople(voiceIdDefault: fallback) }.value
            notice = left > 0 ? Self.leftoverNote : nil
        } catch {
            self.error = CoreErrorText.message(error)
        }
        affected = nil
        await load()
        await store.reloadVoiceAndCharacters()
    }

    // MARK: - 修改

    /// 做一次修改，成功后刷新档案、角色库和审核列表。
    /// `done` 在刷新审核列表之前调用，带上刷新后的人物。
    private func edit<T: Sendable>(_ change: @escaping @Sendable (Project) throws -> T,
                                   done: ((T, [CastingPerson]) -> Void)? = nil) async -> Result<T, any Error> {
        guard !busy else { return .failure(Busy()) }
        busy = true
        defer { busy = false }
        error = nil
        let project = store.project
        do {
            let value = try await Task.detached { try change(project) }.value
            await load()
            await store.reloadVoiceAndCharacters()
            done?(value, people)
            await onEdited?()
            return .success(value)
        } catch {
            return .failure(error)
        }
    }

    private struct Busy: LocalizedError {
        var errorDescription: String? { "上一处修改还没存好，请稍后再试" }
    }

    /// 出错时记下原因并返回 nil。
    private func value<T>(_ result: Result<T, any Error>) -> T? {
        switch result {
        case .success(let v): return v
        case .failure(let e):
            error = CoreErrorText.message(e)
            return nil
        }
    }

    func rename(_ id: Int64, to name: String) async -> RenameResult {
        let old = people.first { $0.id == id }?.name
        let result = await edit({ try $0.renameCastingPerson(personId: id, name: name) }) { [self] result, fresh in
            guard result == .renamed, let old, let new = fresh.first(where: { $0.id == id })?.name else { return }
            onRenamed?(old, new)
        }
        return switch result {
        case .success(.renamed): .renamed
        case .success(.taken(let person, let owner)): .taken(id: person, name: owner)
        case .failure(let e): .failed(CoreErrorText.message(e))
        }
    }

    func setTraits(_ person: CastingPerson, gender: Gender? = nil, age: AgeGroup? = nil) async {
        let (g, a) = (gender ?? person.gender, age ?? person.age)
        _ = value(await edit { try $0.setCastingPersonTraits(personId: person.id, gender: g, age: a) })
    }

    func merge(_ from: Int64, into: Int64) async {
        let fallback = store.voiceID
        let left = value(await edit { try $0.mergeCastingPeople(from: from, into: into, voiceIdDefault: fallback) })
        if let left { notice = left > 0 ? Self.leftoverNote : nil }
    }

    func split(_ part: MergedPerson) async {
        let chapters = value(await edit { try $0.splitCastingPerson(personId: part.id) })
        if let chapters { affected = chapters.isEmpty ? nil : Affected(name: part.name, chapters: chapters) }
    }

    func mark(_ person: CastingPerson, notAPerson: Bool) async {
        let chapters = value(await edit { try $0.markCastingPerson(personId: person.id, notAPerson: notAPerson) })
        if let chapters { affected = chapters.isEmpty ? nil : Affected(name: person.name, chapters: chapters) }
    }

    func dismiss(_ hint: PersonHint) async {
        _ = value(await edit { try $0.dismissPersonHint(from: hint.from, into: hint.into) })
    }

    /// 只留用户改过的条目，下次选角时重新认识全书人物。
    func rebuild() async {
        if value(await edit { try $0.resetCastingPeople() }) != nil {
            affected = nil
            notice = "下次选角时会重新认识全书人物，你改过的角色保留。"
        }
    }

    func clearAffected() { affected = nil }

    /// 名字、别名里含 `text` 的人；`excluding` 是正在合并的那个人。
    func matches(_ text: String, excluding id: Int64? = nil) -> [CastingPerson] {
        let key = text.trimmingCharacters(in: .whitespacesAndNewlines)
        return people.filter { p in
            p.id != id && (key.isEmpty || ([p.name] + p.aliases).contains { $0.localizedCaseInsensitiveContains(key) })
        }
    }
}
