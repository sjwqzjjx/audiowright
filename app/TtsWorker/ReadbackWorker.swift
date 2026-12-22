// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import AWInference
import AWWorkerProtocol
import MLXAudioCore
import MLXAudioSTT

/// 一批回听复用一个模型，逐句串行。只从已解析的本地目录加载，无网络回退。
func runReadback(directory: URL, output: FileHandle) async -> Int32 {
    func send(_ message: WorkerToScheduler) throws {
        try output.write(contentsOf: FrameCodec.encode(message))
    }

    let model: Qwen3ASRModel
    do {
        model = try await Qwen3ASRModel.fromModelDirectory(directory)
    } catch {
        try? send(.loadFailed(message: "本地语音识别模型加载失败，请检查模型文件是否完整。"))
        return 1
    }

    var decoder = FrameDecoder()
    do {
        for await bytes in FileHandle.standardInput.chunkStream() {
            for frame in try decoder.append(bytes) {
                let request = try FrameCodec.decode(SchedulerToWorker.self, from: frame)
                if case .shutdown = request { return 0 }
                guard case .transcribe(let id, let path, let language) = request else { return 3 }
                do {
                    let (_, audio) = try loadAudioArray(from: URL(fileURLWithPath: path), sampleRate: 16_000)
                    guard audio.size > 0 else { throw CocoaError(.fileReadCorruptFile) }
                    let hint: String? = switch language.lowercased().split(separator: "-").first {
                    case "zh", "chinese": "Chinese"
                    case "en", "english": "English"
                    default: nil
                    }
                    let result = model.generate(audio: audio, maxTokens: 4096, language: hint, chunkDuration: 30)
                    try send(.transcript(id: id, text: result.text.trimmingCharacters(in: .whitespacesAndNewlines)))
                } catch {
                    try send(.failed(id: id, error: .init(.invalidRequest, "无法读取这句音频，请检查缓存文件。")))
                }
            }
        }
        return decoder.hasPartialFrame ? 3 : 0
    } catch {
        return 3
    }
}
