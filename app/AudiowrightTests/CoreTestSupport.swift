// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors
// Store 测试的公共工具：临时目录、示例书、假引擎、等待条件。

import AWCore
import Foundation
import XCTest
@testable import Audiowright

enum TestBooks {
    /// 2 卷 3 章，第一章有对白。
    static let small = "第一卷 少年\n第一章 开始\n甲说：“你好。”\n乙走了。\n第二章 继续\n丙来了。\n第二卷 青年\n第三章 结束\n丁。\n"

    /// 中文数字（1…99）。
    static func chinese(_ n: Int) -> String {
        let d = ["", "一", "二", "三", "四", "五", "六", "七", "八", "九"]
        if n < 10 { return d[n] }
        let tens = n / 10 == 1 ? "十" : d[n / 10] + "十"
        return tens + d[n % 10]
    }

    /// 不分卷，chapters 章，每章 1 个标题句 + sentences 句正文（每段一句）。
    /// failMarker 非空时第一章第 3 句写成它（假引擎见到它就失败）。
    static func big(chapters: Int, sentences: Int, failMarker: String? = nil) -> String {
        (1...chapters).map { c in
            let body = (1...sentences).map { i in
                c == 1 && i == 3 && failMarker != nil ? "\(failMarker!)。" : "第\(c)章第\(i)句话在这里。"
            }
            return "第\(chinese(c))章 标题\(c)\n" + body.joined(separator: "\n")
        }.joined(separator: "\n") + "\n"
    }
}

/// 每个测试一个临时目录。
final class TempDir: Sendable {
    let url: URL

    init(_ prefix: String) throws {
        url = FileManager.default.temporaryDirectory.appendingPathComponent("\(prefix)-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
    }

    func write(_ text: String, name: String = "书.txt") throws -> URL {
        let file = url.appendingPathComponent(name)
        try text.write(to: file, atomically: true, encoding: .utf8)
        return file
    }

    /// 直接用 Rust 建好项目（不经过 ImportStore）。
    func createProject(_ text: String, structure: ProjectStructure = .flat) async throws -> URL {
        let session = try ImportSession.open(path: try write(text).path)
        let dest = url.appendingPathComponent("书.awproj")
        _ = try await session.createProject(dest: dest.path, options: ProjectCreateOptions(structure: structure, language: nil),
                                            listener: SilentProgress(), cancel: CancelToken())
        return dest
    }

    deinit { try? FileManager.default.removeItem(at: url) }
}

final class SilentProgress: ImportProgressListener, @unchecked Sendable {
    func onProgress(doneChapters: UInt32, totalChapters: UInt32, chars: UInt64) {}
}

/// 假引擎：每句等 delay 后返回静音；文本含 failMarker 时抛 Failed。记下调用。
final class FakeEngine: TtsEngine, @unchecked Sendable {
    private let lock = NSLock()
    private var calls: [TtsRequest] = []
    private var marker: String?
    private var unavailable = false
    let delay: Duration

    init(delay: Duration = .milliseconds(20), failMarker: String? = nil) {
        self.delay = delay
        self.marker = failMarker
    }

    var requests: [TtsRequest] { lock.withLock { calls } }
    var callCount: Int { lock.withLock { calls.count } }

    func setFailMarker(_ text: String?) { lock.withLock { marker = text } }

    /// 模拟推理服务没启动：所有请求抛 Unavailable（不记调用）。
    func setUnavailable(_ down: Bool) { lock.withLock { unavailable = down } }

    func synthesize(req: TtsRequest) async throws -> TtsAudio {
        if lock.withLock({ unavailable }) { throw EngineError.Unavailable(message: "推理服务连接失败：测试") }
        let fail = lock.withLock { () -> Bool in
            calls.append(req)
            return marker.map { req.text.contains($0) } ?? false
        }
        try await Task.sleep(for: delay)
        if fail { throw EngineError.Failed(message: "测试失败") }
        return TtsAudio(sampleRate: 24_000, modelId: "qwen3-tts-0.6b-customvoice-8bit",
                        pcmF32le: Data(count: 1_200 * 4))
    }
}

extension RenderController {
    /// 打开书不会自己合成：需要合成过程的用例在这里明确要求合成当前章。
    func renderCurrentChapter() async {
        if let chapter = store.selectedChapterID { await enqueueChapter(chapter) }
    }
}

/// 轮询直到条件成立（主线程上检查）。
@MainActor
func waitUntil(_ what: String, timeout: TimeInterval = 20, _ done: @MainActor () -> Bool) async throws {
    let deadline = Date().addingTimeInterval(timeout)
    while !done() {
        if Date() > deadline { XCTFail("等待超时：\(what)"); return }
        try await Task.sleep(for: .milliseconds(30))
    }
}

/// 没有性别和年龄的声音，和用户自己的克隆一样。
func plainVoice(_ id: String) -> LibraryVoice {
    LibraryVoice(id: id, gender: .unknown, age: .unknown, native: true, offRole: false, similar: [])
}
