// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

extension VoiceVault {
    /// 一批装好后只写一次索引。返回每一项的错误，nil 表示已装好；一个坏文件不影响其他声音。
    func install(_ items: [(voice: BuiltinVoice, file: Data)]) -> [(any Error)?] {
        let ready = items.map { item in
            Result { (try item.voice.manifest(), VoiceAssets(pcm: try item.voice.decode(item.file), original: item.file,
                                                             evidence: Data())) }
        }
        let refused: Set<String>
        do {
            refused = try add(ready.compactMap { try? $0.get() })
        } catch {
            return items.map { _ in error }
        }
        return zip(items, ready).map { item, result in
            if case .failure(let error) = result { return error }
            return refused.contains(item.voice.voiceID) ? VoiceVaultError.revoked : nil
        }
    }
}
