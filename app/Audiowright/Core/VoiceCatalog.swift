// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

/// 一个可选的声音。M1 只有 Qwen3-TTS CustomVoice 的内置音色。
struct VoiceOption: Identifiable, Hashable, Sendable {
    /// 存进项目的声音 id，例如 "qwen3:vivian"
    let id: String
    let name: String
    var detail: String
    /// 最擅长的语言：zh / en / ja / ko
    let language: String
    /// 角色色板序号（头像圆球颜色）
    let colorIndex: Int
    /// 云端声音（火山引擎）：要联网、按字计费。
    var isCloud = false
    /// 能按情绪合成。
    var supportsEmotion = true
    /// 下拉列表里归到的子菜单；nil 直接列出。
    var group: String?
    /// 适合念旁白。只有内置声音库会标出不适合的。
    var narrates = true
}

/// 选项仅缓存显示信息，授权和素材在每次请求时重新核对。
private final class VoiceOptions: @unchecked Sendable {
    private let lock = NSLock()
    private var items: [VoiceOption] = []

    func read() -> [VoiceOption] { lock.withLock { items } }
    func update(_ choices: [VoiceOption]) { lock.withLock { items = choices } }
}

enum VoiceCatalog {
    static let defaultID = "qwen3:vivian"

    private static let custom = VoiceOptions()
    static var all: [VoiceOption] { builtins + custom.read() }
    static func fixed(_ records: [VoiceRecord], language: String) -> [VoiceRecord] {
        records.filter { $0.isUsable && $0.id.hasPrefix("clone:") }.sorted {
            if ($0.language == language) != ($1.language == language) { return $0.language == language }
            return $0.id < $1.id
        }
    }

    static func fixedChoices(language: String) -> [VoiceOption] {
        ordered(for: language).filter { $0.id.hasPrefix("clone:") }
    }

    /// 选角可以自动分配的声音。顺序与 `fixed` 一致，不随声音库列表的显示顺序变化。
    static func assignable(language: String) -> [LibraryVoice] {
        assignable(fixedChoices(language: language).map { ($0.id, $0.language) }, book: language)
    }

    static func assignable(_ records: [VoiceRecord], language: String) -> [LibraryVoice] {
        assignable(fixed(records, language: language).map { ($0.id, $0.language) }, book: language)
    }

    /// 内置声音带有性别、年龄和相近关系；方言不自动分配；
    /// 其他语言的只在一个本语言声音都没有时才用普通话的顶上。用户自己的声音都可以用。
    private static func assignable(_ voices: [(id: String, language: String)], book: String) -> [LibraryVoice] {
        let library = BuiltinVoices.shared
        let sorted = voices.sorted {
            if ($0.language == book) != ($1.language == book) { return $0.language == book }
            return $0.id < $1.id
        }
        func pick(_ spoken: String) -> [LibraryVoice] { sorted.compactMap { voice in
            guard let info = library[voice.id] else {
                return LibraryVoice(id: voice.id, gender: .unknown, age: .unknown, native: voice.language == book,
                                    offRole: false, similar: [])
            }
            guard info.castable(in: spoken) else { return nil }
            return LibraryVoice(id: voice.id, gender: info.coreGender, age: info.coreAge, native: spoken == book,
                                offRole: Set(info.uses).isSubset(of: ["旁白", "说书", "搞笑"]),
                                similar: info.similar.compactMap { library.voiceID(of: $0) })
        } }
        let found = pick(book)
        return found.isEmpty ? pick("zh") : found
    }

    /// 自己的声音在前，内置声音按目录顺序在后。
    static func update(_ records: [VoiceRecord]) {
        let usable = records.filter(\.isUsable)
        let mine = usable.filter { !BuiltinVoices.shared.contains($0.id) }.map {
            VoiceOption(id: $0.id, name: $0.name, detail: "声音库 · 第 \($0.revision) 版",
                        language: $0.language, colorIndex: 5, supportsEmotion: false)
        }
        let builtin = usable.compactMap { BuiltinVoices.shared.index($0.id) }.sorted().map { option(at: $0) }
        custom.update(mine + builtin)
    }

    private static func option(at index: Int) -> VoiceOption {
        let v = BuiltinVoices.shared.voices[index]
        return VoiceOption(id: v.voiceID, name: v.name, detail: v.detail, language: v.language, colorIndex: index % 10,
                           supportsEmotion: false, group: v.group, narrates: v.narrates)
    }

    static let builtins: [VoiceOption] = [
        VoiceOption(id: "qwen3:vivian", name: "Vivian", detail: "明亮的年轻女声 · 中文", language: "zh", colorIndex: 0),
        VoiceOption(id: "qwen3:serena", name: "Serena", detail: "温柔的女声 · 中文", language: "zh", colorIndex: 4),
        VoiceOption(id: "qwen3:uncle_fu", name: "Uncle Fu", detail: "醇厚的中年男声 · 中文", language: "zh", colorIndex: 3),
        VoiceOption(id: "qwen3:dylan", name: "Dylan", detail: "北京腔青年男声 · 中文", language: "zh", colorIndex: 6),
        VoiceOption(id: "qwen3:eric", name: "Eric", detail: "带川味的男声 · 中文", language: "zh", colorIndex: 9),
        VoiceOption(id: "qwen3:ryan", name: "Ryan", detail: "有活力的男声 · 英文", language: "en", colorIndex: 1),
        VoiceOption(id: "qwen3:aiden", name: "Aiden", detail: "阳光的美式男声 · 英文", language: "en", colorIndex: 2),
        VoiceOption(id: "qwen3:ono_anna", name: "Ono Anna", detail: "俏皮的女声 · 日文", language: "ja", colorIndex: 8),
        VoiceOption(id: "qwen3:sohee", name: "Sohee", detail: "温暖的女声 · 韩文", language: "ko", colorIndex: 5),
    ]

    /// 找不到时退回默认声音。
    static func option(_ id: String?) -> VoiceOption {
        if let v = all.first(where: { $0.id == id }) ?? cloud.first(where: { $0.id == id }) { return v }
        if let id, let index = BuiltinVoices.shared.index(id) {
            var missing = option(at: index)
            missing.detail = "内置声音还没下载，请在声音库下载"
            return missing
        }
        if let id, id.hasPrefix("clone:") {
            return VoiceOption(id: id, name: "声音不可用", detail: "请在声音库核对授权或重连",
                               language: "", colorIndex: 5, supportsEmotion: false)
        }
        return builtins[0]
    }

    /// 云端声音（来自核心的声音目录）。
    static let cloud: [VoiceOption] = voiceCatalog().filter { $0.engine == .volc }.enumerated().map { i, v in
        VoiceOption(id: v.id, name: v.displayName, detail: "\(v.style) · 云端", language: v.languages.first ?? "zh",
                    colorIndex: (i + 3) % 10, isCloud: true, supportsEmotion: v.supportsEmotion)
    }

    /// 下拉列表里的声音：本机在前；“只用本机”时不列云端。
    static func choices(language: String, localOnly: Bool) -> [VoiceOption] {
        ordered(for: language) + (localOnly ? [] : cloud.filter { $0.language == language })
    }

    /// 适合某种书的声音排在前面（中文书先列中文声音）。
    static func ordered(for language: String) -> [VoiceOption] {
        all.filter { $0.language == language } + all.filter { $0.language != language }
    }

    /// 导入时挑旁白用：内置声音库只列适合旁白和说书的。
    static func narrators(for language: String) -> [VoiceOption] {
        ordered(for: language).filter { $0.narrates && ($0.group == nil || $0.language == language) }
    }

    /// 试听用的固定示例句。
    static func sampleText(language: String) -> String {
        switch language {
        case "en": "The rain had been falling since dusk, and the old clock on the wall seemed to hesitate with every tick."
        case "ja": "雨は夕方から降り続き、壁の古い時計はゆっくりと時を刻んでいた。"
        default: "雨是从傍晚开始下的，墙上的旧钟走得很慢，秒针每一下都像在犹豫。"
        }
    }
}
