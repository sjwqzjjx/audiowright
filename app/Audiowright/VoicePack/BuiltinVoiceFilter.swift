// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

/// 内置声音库的筛选条件。空字符串表示不限。
struct BuiltinVoiceFilter: Equatable {
    var text = ""
    var dialect = ""
    var gender = ""
    var age = ""
    var use = ""
    var installedOnly = false

    var isActive: Bool { self != BuiltinVoiceFilter() }

    func apply(_ voices: [BuiltinVoice], installed: Set<String>) -> [BuiltinVoice] {
        let words = text.split(whereSeparator: \.isWhitespace)
        return voices.filter { v in
            (dialect.isEmpty || v.dialect == dialect) && (gender.isEmpty || v.gender == gender)
                && (age.isEmpty || v.age == age) && (use.isEmpty || v.uses.contains(use))
                && (!installedOnly || installed.contains(v.voiceID))
                && words.allSatisfy { "\(v.name) \(v.trait) \(v.detail)".localizedCaseInsensitiveContains($0) }
        }
    }

    /// 某一项在目录里出现过的取值，按目录顺序。
    static func options(_ voices: [BuiltinVoice], _ value: (BuiltinVoice) -> [String]) -> [String] {
        var seen = Set<String>()
        return voices.flatMap(value).filter { seen.insert($0).inserted }
    }
}
