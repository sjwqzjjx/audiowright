// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

/// 界面冒烟用的假引擎：每句等一会儿返回静音；文本含“会失败”时报错，用来看失败行的样子。
final class SmokeEngine: TtsEngine, @unchecked Sendable {
    private let delay: Duration

    init(delay: Duration = .milliseconds(400)) { self.delay = delay }

    func synthesize(req: TtsRequest) async throws -> TtsAudio {
        try await Task.sleep(for: delay)
        if req.text.contains("会失败") { throw EngineError.Failed(message: "工作进程意外退出") }
        return TtsAudio(sampleRate: 24_000, modelId: "qwen3-tts-1.7b-customvoice-8bit", pcmF32le: Data(count: 24_000 * 4))
    }
}
