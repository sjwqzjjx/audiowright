// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

/// 界面冒烟与测试用的假选角 LLM：按请求里的 schema 回答，驱动真实的 Rust 选角流程。
/// 第 1 步（schema 含 characters）返回固定角色表；第 2 步（schema 含 lines）按 minItems 条数、
/// 在 speaker 枚举里轮流挑非旁白的说话人，置信度高低交替（便于看低置信度的样子）。
/// `holdAfter` 次调用之后一直等到被取消（看“运行中”的样子）。
final class ScriptedCastingLlm: LlmEngine, @unchecked Sendable {
    struct Role: Sendable {
        let name: String
        let gender: String
        let age: String
        let description: String
    }

    static let defaultRoles = [
        Role(name: "林舟", gender: "male", age: "young", description: "沉默寡言的青年"),
        Role(name: "苏晚", gender: "female", age: "young", description: "冒雨来访的女子"),
    ]

    private let roles: [Role]
    private let holdAfter: Int?
    private let delay: Duration
    private let lock = NSLock()
    private var calls = 0

    init(roles: [Role] = ScriptedCastingLlm.defaultRoles, holdAfter: Int? = nil, delay: Duration = .zero) {
        self.roles = roles
        self.holdAfter = holdAfter
        self.delay = delay
    }

    var callCount: Int { lock.withLock { calls } }

    func completeJson(request: LlmJsonRequest) async throws -> String {
        // 整理全书人物的请求不计入次数
        if request.schemaName.hasPrefix("dossier_") { return dossier(request) }
        let n = lock.withLock {
            calls += 1
            return calls
        }
        if let holdAfter, n > holdAfter {
            do { try await Task.sleep(for: .seconds(3600)) } catch { throw LlmError.Cancelled }
        }
        if delay > .zero { try? await Task.sleep(for: delay) }
        let schema = (try? JSONSerialization.jsonObject(with: Data(request.schemaJson.utf8))) as? [String: Any]
        let props = schema?["properties"] as? [String: Any] ?? [:]
        if let characters = props["characters"] as? [String: Any] {
            return roster(limit: characters["maxItems"] as? Int ?? roles.count)
        }
        if let who = props["who"] as? [String: Any] { return numbered(who, request: request, registers: props["new"] != nil) }
        if let lines = props["lines"] as? [String: Any] { return verdicts(lines) }
        return #"{"ok":true}"#
    }

    /// 认识全书人物：固定角色表里的写法是角色，其余都不是；不归并，也没有先称呼后名字的。
    private func dossier(_ request: LlmJsonRequest) -> String {
        let surfaces = request.user.split(separator: "\n").compactMap { line -> String? in
            guard let dot = line.range(of: ". "), Int(line[..<dot.lowerBound]) != nil else { return nil }
            return String(line[dot.upperBound...])
        }
        switch request.schemaName {
        case "dossier_people":
            let items = surfaces.map { surface -> [String: Any] in
                let role = roles.first { $0.name == surface }
                return ["kind": role == nil ? "other" : "person", "name": surface, "aliases": [String](),
                        "gender": role?.gender ?? "unknown", "age": role?.age ?? "unknown", "description": role?.description ?? ""]
            }
            return Self.json(["people": items])
        case "dossier_links": return Self.json(["links": surfaces.map { _ in "different" }])
        default: return Self.json(["reveals": surfaces.map { _ in [Int]() }])
        }
    }

    private func roster(limit: Int) -> String {
        Self.json(["characters": roles.prefix(limit).map(Self.entry)])
    }

    private static func entry(_ r: Role) -> [String: Any] {
        ["name": r.name, "aliases": [String](), "gender": r.gender, "age": r.age, "description": r.description]
    }

    private func verdicts(_ lines: [String: Any]) -> String {
        let count = lines["minItems"] as? Int ?? 0
        let item = lines["items"] as? [String: Any]
        let props = item?["properties"] as? [String: Any]
        let short = props?["s"] != nil
        let speakerEnum = (props?[short ? "s" : "speaker"] as? [String: Any])?["enum"] as? [String] ?? []
        let names = roles.map(\.name)
        let speakers = speakerEnum.filter { names.contains($0) }
        let pool = speakers.isEmpty ? Array(speakerEnum.prefix(1)) : speakers
        let out: [[String: Any]] = (0..<count).map { i in
            [short ? "s" : "speaker": pool.isEmpty ? "" : pool[i % pool.count],
             short ? "e" : "emotion": i % 3 == 2 ? "sad" : "neutral",
             short ? "i" : "intensity": 0.5, short ? "c" : "confidence": i % 2 == 0 ? 0.95 : 0.6]
        }
        return Self.json(["lines": out])
    }

    /// 有全书档案时按台词编号回答：在文中提到的角色里轮流挑，列表外的当场登记，
    /// 隔一句标为拿不准；复核时仍然拿不准。
    private func numbered(_ who: [String: Any], request: LlmJsonRequest, registers: Bool) -> String {
        let keys = who["required"] as? [String] ?? []
        let present = roles.filter { request.user.contains($0.name) }
        let numbers = keys.compactMap { Int($0.dropFirst()) }
        let names = numbers.map { present.isEmpty ? "未知" : present[($0 - 1) % present.count].name }
        var out: [String: Any] = [
            "who": Dictionary(uniqueKeysWithValues: zip(keys, names)),
            "doubt": numbers.filter { $0 % 2 == 0 },
        ]
        if registers {
            let unlisted = present.filter { names.contains($0.name) && !request.user.contains("\"name\":\"\($0.name)\"") }
            out["new"] = unlisted.map(Self.entry)
            out["mood"] = numbers.filter { $0 % 3 == 0 }.map { ["d": $0, "e": "sad", "i": 0.5] as [String: Any] }
        }
        return Self.json(out)
    }

    private static func json(_ value: Any) -> String {
        guard let data = try? JSONSerialization.data(withJSONObject: value) else { return "{}" }
        return String(decoding: data, as: UTF8.self)
    }
}
