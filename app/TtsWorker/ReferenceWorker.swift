// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWInference
import Foundation
import MLX
import MLXAudioCore
import MLXAudioVAD
import MLXAudioSTS

/// 单独进程做参考音处理，退出后释放 VAD 和降噪权重，再启动 ASR。
func prepareReference(root: URL, input: URL, destination: URL) -> Int32 {
    do {
        let catalog = ModelCatalog(root: root)
        let (_, signal) = try loadAudioArray(from: input, sampleRate: 48_000)
        let raw = signal.asArray(Float.self)
        var speech: [Range<Int>]?
        if let directory = catalog.speechDetector {
            let detector = try SileroVAD.fromModelDirectory(directory)
            let downsampled = try resampleAudio(raw, from: 48_000, to: 16_000)
            speech = try detector.getSpeechTimestamps(MLXArray(downsampled)).map { ($0.start * 3)..<($0.end * 3) }
        }
        let result = try ReferenceAnalysis.select(raw, speech: speech)
        var selected = Array(raw[result.range])
        var notes = result.remarks
        var filtered = false
        if result.noisy {
            if let directory = catalog.speechFilter {
                let filter = try DeepFilterNetModel.fromLocal(directory, subfolder: "v3")
                selected = try filter.enhance(MLXArray(selected)).asArray(Float.self)
                filtered = true
            } else {
                notes.append("未安装 DeepFilterNet，保留底噪，请试听。")
            }
        }
        let mono = try ReferenceAnalysis.normalize(resampleAudio(selected, from: 48_000, to: 24_000))
        let report = ReferenceReport(pcm: mono.withUnsafeBytes { Data($0) }, startFrame: result.range.lowerBound,
                                     remarks: notes, filtered: filtered)
        try JSONEncoder().encode(report).write(to: destination, options: .atomic)
        return 0
    } catch {
        return 1
    }
}
