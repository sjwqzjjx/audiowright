// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Darwin
import Foundation
import MLXAudioCore
import MLXAudioTTS

/// 已加载的模型按目录缓存，进程存活期间复用（服务崩溃后由 launchd 重新拉起，模型重新加载）。
actor ModelCache {
    static let shared = ModelCache()
    private var models: [String: SpeechGenerationModel] = [:]
    private(set) var loadCount = 0

    func model(at dir: String) async throws -> SpeechGenerationModel {
        if let cached = models[dir] { return cached }
        let loaded = try await TTS.loadModel(modelRepo: dir)
        loadCount += 1
        models[dir] = loaded
        return loaded
    }
}

final class Service: NSObject, InferenceServiceProtocol {
    func synthesize(
        text: String,
        voice: String,
        modelDir: String,
        reply: @escaping (Data?, Int, String?) -> Void
    ) {
        // 测试用：返回指定秒数的静音，只测 XPC 传输耗时
        if modelDir.hasPrefix("echo-silence:"), let seconds = Int(modelDir.dropFirst("echo-silence:".count)) {
            let samples = [Float](repeating: 0, count: seconds * 24_000)
            reply(samples.withUnsafeBufferPointer { Data(buffer: $0) }, 24_000, nil)
            return
        }
        // 测试用：先等指定毫秒再回传 1 秒静音，用来在请求进行中杀掉服务
        if modelDir.hasPrefix("slow-echo:"), let ms = Int(modelDir.dropFirst("slow-echo:".count)) {
            Task {
                try? await Task.sleep(for: .milliseconds(ms))
                let samples = [Float](repeating: 0, count: 24_000)
                reply(samples.withUnsafeBufferPointer { Data(buffer: $0) }, 24_000, nil)
            }
            return
        }
        Task {
            do {
                let model = try await ModelCache.shared.model(at: modelDir)
                // 小块流式解码：语音解码器的中间数据和一次解码的 token 数成正比，
                // 整句一次解码（generate）长句峰值近 19 GB，按 0.8 秒一块解码约 3.5 GB，音频一致。
                var samples = [Float]()
                for try await event in model.generateStream(
                    text: text, voice: voice, refAudio: nil, refText: nil, language: "Chinese",
                    generationParameters: model.defaultGenerationParameters,
                    streamingInterval: InferenceLimits.decodeIntervalSeconds
                ) {
                    if case .audio(let chunk) = event { samples += chunk.asArray(Float.self) }
                }
                reply(samples.withUnsafeBufferPointer { Data(buffer: $0) }, model.sampleRate, nil)
            } catch {
                reply(nil, 0, "\(error)")
            }
        }
    }

    func modelLoadCount(reply: @escaping (Int) -> Void) {
        Task { reply(await ModelCache.shared.loadCount) }
    }

    func peakMemoryMB(reply: @escaping (Int) -> Void) {
        var info = task_vm_info_data_t()
        var count = mach_msg_type_number_t(MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<natural_t>.size)
        let result = withUnsafeMutablePointer(to: &info) {
            $0.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), $0, &count)
            }
        }
        reply(result == KERN_SUCCESS ? Int(info.ledger_phys_footprint_peak / 1_048_576) : -1)
    }
}
