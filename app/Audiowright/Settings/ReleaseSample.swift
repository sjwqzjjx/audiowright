// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AVFoundation
import AWCore
import Foundation

/// 公版片段取自仓库的两本测试书，出处与改写见 release/README.md。
enum ReleaseSample: String, CaseIterable, Sendable {
    case journey = "西游记"
    case pride = "Pride and Prejudice"

    private var text: String {
        switch self {
        case .journey:
            """
            第一回 水帘洞
            　　众猴把他围住，问道：“里面怎么样？水有多深？”
            　　石猴道：“没水！没水！原来是一座铁板桥，桥那边是一座天造地设的家当。”
            　　众猴道：“怎见得是个家当？”
            """
        case .pride:
            """
            CHAPTER I.

            “What is his name?”

            “Bingley.”

            “Is he married or single?”

            “Oh, single, my dear, to be sure! A single man of large fortune; four or five thousand a year. What a fine thing for our girls!”
            """
        }
    }

    func create(in root: URL, profile: String = "sample", engine: (any TtsEngine)? = nil) async throws -> URL {
        let fm = FileManager.default
        let workspace = root.appendingPathComponent("示例 · \(rawValue) · \(UUID().uuidString.prefix(8))")
        try fm.createDirectory(at: root, withIntermediateDirectories: true)
        try fm.createDirectory(at: workspace, withIntermediateDirectories: false)
        let url = workspace.appendingPathComponent("\(rawValue).awproj")
        let source = workspace.appendingPathComponent("\(rawValue).txt")
        var finished = false
        defer { if !finished { try? fm.removeItem(at: workspace) } }
        try text.write(to: source, atomically: true, encoding: .utf8)
        let session = try ImportSession.open(path: source.path)
        let listener = SampleEvents()
        _ = try await session.createProject(dest: url.path,
                options: ProjectCreateOptions(structure: .flat, language: self == .journey ? "zh" : "en"),
                listener: listener, cancel: CancelToken())
        let project = try Project.open(path: url.path)
        _ = try project.setNarrationMode(mode: .multi)
        let names = self == .journey ? ["众猴", "石猴"] : ["Mrs. Bennet", "Mr. Bennet"]
        let actors = try names.enumerated().map { index, name in
            let id = try project.addCharacter(name: name, gender: index == 0 ? .female : .male, age: .adult)
            _ = try project.setCharacterVoice(characterId: id, voiceId: index == 0 ? "qwen3:Vivian" : "qwen3:Ryan")
            return id
        }
        for chapter in try project.chapters() {
            var speaker = 0
            for line in try project.segments(chapterId: chapter.id, offset: 0, limit: 200) where line.kind == .dialogue {
                let text = line.textRaw
                if text.contains("里面") || text.contains("水有多深") || text.contains("怎见")
                    || text.contains("Bingley") || text.contains("single, my dear") { speaker = 0 }
                if text.contains("没水") || text.contains("铁板桥") || text.contains("his name")
                    || text.contains("married or single") { speaker = 1 }
                _ = try project.setSegmentSpeaker(segmentId: line.id, characterId: actors[speaker])
            }
        }
        // 使用当前目标档位，实际产物记录系统声音。后续编辑仍走用户配置的本机模型。
        let renderer = try Renderer.start(project: project, engine: engine ?? SampleSpeech(chinese: self == .journey),
            listener: listener, config: RendererConfig(concurrency: 1, voiceIdDefault: "qwen3:Vivian",
                                                       lookahead: 4, modelProfile: profile))
        do {
            _ = try await renderer.performBlocking { try $0.enqueueBook() }
            let deadline = ContinuousClock.now + .seconds(90)
            while true {
                let status = try project.bookRenderStatus()
                if status.total > 0 && status.ready == status.total { break }
                guard status.failed == 0, ContinuousClock.now < deadline else {
                    throw ReleaseDownload.Failure("示例朗读失败，请检查系统中文和英文语音是否已安装。")
                }
                try await Task.sleep(for: .milliseconds(100))
            }
        } catch {
            await renderer.shutdown()
            throw error
        }
        await renderer.shutdown()
        finished = true
        return url
    }
}

private final class SampleEvents: ImportProgressListener, CoreEventListener {
    func onProgress(doneChapters: UInt32, totalChapters: UInt32, chars: UInt64) {}
    func onEvent(event: CoreEvent) {}
}

/// 仅在本机生成公开示例的朗读，不随安装包分发系统语音输出。
private final class SampleSpeech: TtsEngine {
    let chinese: Bool
    init(chinese: Bool) { self.chinese = chinese }

    func synthesize(req: TtsRequest) async throws -> TtsAudio {
        let other = req.voiceId == "qwen3:Ryan"
        let voice = chinese ? (other ? "Meijia" : "Tingting") : (other ? "Daniel" : "Samantha")
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("\(UUID()).aiff")
        defer { try? FileManager.default.removeItem(at: file) }
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/usr/bin/say")
        process.arguments = ["-v", voice, "-o", file.path, req.text]
        try process.run()
        await withTaskCancellationHandler {
            process.waitUntilExit()
        } onCancel: {
            if process.isRunning { process.terminate() }
        }
        try Task.checkCancellation()
        let audio = try AVAudioFile(forReading: file)
        guard process.terminationStatus == 0, audio.length > 0, audio.length < 10_000_000,
              let buffer = AVAudioPCMBuffer(pcmFormat: audio.processingFormat, frameCapacity: UInt32(audio.length))
        else { throw EngineError.Failed(message: "系统语音不可用") }
        try audio.read(into: buffer)
        guard let samples = buffer.floatChannelData, buffer.frameLength > 0 else {
            throw EngineError.Failed(message: "示例语音为空")
        }
        return TtsAudio(sampleRate: UInt32(audio.processingFormat.sampleRate),
                        modelId: "macos-say-\(voice)@\(ProcessInfo.processInfo.operatingSystemVersionString)",
                        pcmF32le: Data(bytes: samples[0], count: Int(buffer.frameLength) * 4))
    }
}
