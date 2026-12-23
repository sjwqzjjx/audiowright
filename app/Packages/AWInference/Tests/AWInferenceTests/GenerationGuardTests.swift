// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import Testing
import AWInferenceProtocol
@testable import AWInference

/// 推理服务退出或崩溃后，生成工具不能变成孤儿；App 侧进程也要先占预算。
struct GenerationGuardTests {
    private func makeRoot(lm: String) throws -> URL {
        let root = try TestModels.makeRoot()
        let fm = FileManager.default
        let snapshot = root.appendingPathComponent("hub/models--Serveurperso--ACE-Step-1.5-GGUF/snapshots/test")
        try fm.createDirectory(at: snapshot, withIntermediateDirectories: true)
        for file in [GenerationProcess.lm, GenerationProcess.dit, "Qwen3-Embedding-0.6B-Q8_0.gguf", "vae-BF16.gguf"] {
            try Data().write(to: snapshot.appendingPathComponent(file))
        }
        for (name, body) in [("ace-lm", lm), ("ace-synth", "exit 0")] {
            let url = root.appendingPathComponent(name)
            try Data("#!/bin/sh\n\(body)\n".utf8).write(to: url)
            try fm.setAttributes([.posixPermissions: 0o700], ofItemAtPath: url.path)
        }
        return root
    }

    private func waitUntil(_ seconds: Double = 5, _ condition: () -> Bool) async -> Bool {
        let deadline = ContinuousClock.now + .seconds(seconds)
        while ContinuousClock.now < deadline {
            if condition() { return true }
            try? await Task.sleep(for: .milliseconds(20))
        }
        return condition()
    }

    @Test func toolDiesWithTheService() async throws {
        let root = try makeRoot(lm: "echo $$ > \"$(dirname \"$0\")/pid\"\nexec /bin/sleep 60")
        defer { try? FileManager.default.removeItem(at: root) }
        let service = Process()
        service.executableURL = try #require(ProcessWorkerHandleTests.workerURL())
        service.arguments = ["--generate", root.path]
        try service.run()
        let pidFile = root.appendingPathComponent("pid")
        func toolPID() -> Int32? {
            (try? String(contentsOf: pidFile, encoding: .utf8))
                .flatMap { Int32($0.trimmingCharacters(in: .whitespacesAndNewlines)) }
        }
        try #require(await waitUntil { toolPID() != nil })
        let tool = try #require(toolPID())
        // 工具登记在归属记录里，看护进程万一也没了，下次启动仍能清理它
        func workspace() -> (url: URL, owner: GenerationWorkspace.Owner)? {
            let parent = FileManager.default.temporaryDirectory
            let names = (try? FileManager.default.contentsOfDirectory(atPath: parent.path)) ?? []
            for name in names where name.hasPrefix(GenerationWorkspace.prefix) {
                let url = parent.appendingPathComponent(name)
                guard let data = try? Data(contentsOf: url.appendingPathComponent("owner.json")),
                      let owner = try? JSONDecoder().decode(GenerationWorkspace.Owner.self, from: data),
                      owner.service.pid == service.processIdentifier else { continue }
                return (url, owner)
            }
            return nil
        }
        // 服务被强杀后不会自己删目录
        defer { if let left = workspace() { try? FileManager.default.removeItem(at: left.url) } }
        #expect(await waitUntil { workspace()?.owner.tool?.pid == tool })
        // 看护进程记下工具后再强杀服务
        try await Task.sleep(for: .milliseconds(300))
        #expect(kill(tool, 0) == 0)
        kill(service.processIdentifier, SIGKILL)
        service.waitUntilExit()
        let gone = await waitUntil { kill(tool, 0) != 0 }
        #expect(gone, "服务被强杀后生成工具仍在运行")
        if !gone { kill(tool, SIGKILL) }
    }

    /// 服务退出时，原来的 pid 可能已经是别的进程：启动时刻对不上就不动手。
    @Test func guardSparesAProcessThatReusedThePID() async throws {
        let root = try TestModels.makeRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        // 每次调用记一行；changing 每次给出不同的启动时刻
        func fakePS(_ name: String, _ output: String) throws -> URL {
            let url = root.appendingPathComponent(name)
            try Data("#!/bin/sh\necho x >> \"$0.log\"\n\(output)\n".utf8).write(to: url)
            try FileManager.default.setAttributes([.posixPermissions: 0o700], ofItemAtPath: url.path)
            return url
        }
        func calls(_ ps: URL) -> Int { (try? Data(contentsOf: ps.appendingPathExtension("log")).count / 2) ?? 0 }
        for (ps, killed) in [(try fakePS("same", "echo start"), true),
                             (try fakePS("changing", "/usr/bin/wc -l < \"$0.log\""), false)] {
            let target = Process()
            target.executableURL = URL(fileURLWithPath: "/bin/sleep")
            target.arguments = ["60"]
            try target.run()
            defer { if target.isRunning { target.terminate() } }
            let guardian = try ChildGuard(ps: ps.path)
            try guardian.protect(target.processIdentifier)
            try #require(await waitUntil { calls(ps) == 1 })
            // 不写收尾标记就关掉管道，等于服务崩溃
            try guardian.pipe.fileHandleForWriting.close()
            try #require(await waitUntil { calls(ps) == 2 })
            #expect(await waitUntil(killed ? 5 : 0.5) { !target.isRunning } == killed)
        }
    }

    /// 描述可能来自书稿，命令行对本机其他用户可见。
    @Test func soundPromptIsPassedInAPrivateFile() async throws {
        let root = try TestModels.makeRoot()
        defer { try? FileManager.default.removeItem(at: root) }
        let fm = FileManager.default
        let snapshot = root.appendingPathComponent("snapshot")
        for name in ["mlx", "text_encoder", "tokenizer"] {
            try fm.createDirectory(at: snapshot.appendingPathComponent(name), withIntermediateDirectories: true)
        }
        try Data("{}".utf8).write(to: snapshot.appendingPathComponent("model_index.json"))
        let tool = root.appendingPathComponent("aw-sfx-worker")
        try Data("""
        #!/bin/sh
        out=$(dirname "$0")
        printf '%s\n' "$@" > "$out/args"
        while [ $# -gt 0 ]; do
          if [ "$1" = "--prompt-file" ]; then
            /bin/cp "$2" "$out/prompt"
            /usr/bin/stat -f %Lp "$(dirname "$2")" > "$out/mode"
          fi
          shift
        done
        exit 1
        """.utf8).write(to: tool)
        try fm.setAttributes([.posixPermissions: 0o700], ofItemAtPath: tool.path)
        let prompt = "书稿里的秘密雨声"
        let process = GenerationProcess(tools: GenerationTools(directory: root),
                                        request: GenerationRequest(mode: .soundEffect, prompt: prompt, seconds: 5, seed: 1),
                                        snapshot: snapshot)
        await #expect(throws: InferenceError.self) { try await process.generate() }
        let read = { (name: String) in try String(contentsOf: root.appendingPathComponent(name), encoding: .utf8) }
        #expect(!(try read("args")).contains(prompt))
        #expect(try read("prompt") == prompt)
        #expect(try read("mode") == "700\n")
    }

    @Test func cleanupKillsOnlyVerifiedLeftovers() async throws {
        let parent = try TestModels.makeRoot()
        defer { try? FileManager.default.removeItem(at: parent) }
        func sleeper() throws -> Process {
            let process = Process()
            process.executableURL = URL(fileURLWithPath: "/bin/sleep")
            process.arguments = ["60"]
            try process.run()
            return process
        }
        let dead = try sleeper(), orphan = try sleeper(), stranger = try sleeper()
        defer { for item in [orphan, stranger] where item.isRunning { item.terminate() } }
        let gone = try #require(ProcessIdentity(pid: dead.processIdentifier))
        dead.terminate()
        dead.waitUntilExit()
        let orphanID = try #require(ProcessIdentity(pid: orphan.processIdentifier))
        // 身份对不上：pid 相同但启动时刻不同
        let encoded = try JSONEncoder().encode(try #require(ProcessIdentity(pid: stranger.processIdentifier)))
        var json = try #require(JSONSerialization.jsonObject(with: encoded) as? [String: Any])
        json["startSeconds"] = 1
        let strangerID = try JSONDecoder().decode(ProcessIdentity.self, from: JSONSerialization.data(withJSONObject: json))
        func folder(_ name: String, _ owner: GenerationWorkspace.Owner?) throws -> URL {
            let url = parent.appendingPathComponent(GenerationWorkspace.prefix + name)
            try FileManager.default.createDirectory(at: url, withIntermediateDirectories: false)
            if let owner { try JSONEncoder().encode(owner).write(to: url.appendingPathComponent("owner.json")) }
            return url
        }
        let first = try folder("a", .init(service: gone, tool: orphanID))
        let second = try folder("b", .init(service: gone, tool: strangerID))
        let unknown = try folder("c", nil)
        let mine = try GenerationWorkspace(in: parent)
        GenerationWorkspace.cleanStale(in: parent)
        #expect(await waitUntil { !orphan.isRunning })
        #expect(stranger.isRunning)
        #expect(!FileManager.default.fileExists(atPath: first.path))
        #expect(!FileManager.default.fileExists(atPath: second.path))
        #expect(FileManager.default.fileExists(atPath: unknown.path))
        #expect(FileManager.default.fileExists(atPath: mine.url.path))
    }
}

extension SchedulerLifecycleTests {
    /// 录音处理前先占预算：空闲的 TTS 进程真正退出后才应答，归还前不再拉起新的。
    @Test func voicePreparationHoldsBudgetUntilReleased() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 4096)
        let worker = try #require(try await busyWorkers(h, ["a"]).first)
        try await complete(h, worker)
        worker.delayExit.update { $0 = true }
        let granted = Observed(false)
        let hold = Task {
            try await h.scheduler.holdMemory(id: "clip", peakMB: MemoryBudget.voicePreparationPeakMB)
            granted.update { $0 = true }
        }
        try #require(await worker.waitForTermination())
        try await Task.sleep(for: .milliseconds(60))
        #expect(!granted.current)
        worker.crash()
        try await hold.value
        await h.submit("b")
        #expect(h.launcher.launched.count == 1)
        await h.scheduler.releaseMemory(id: "clip")
        #expect(await h.scheduler.reservations.isEmpty)
        let next = try #require(await h.launcher.waitForLaunches(2).last)
        next.emitReady()
        try #require(await next.waitForSynthesize(count: 1))
        try await complete(h, next)
        await h.finish()
    }

    /// XPC 不保证先后：归还先到、重复到，都不能留下永久占用。
    @Test func memoryReleaseToleratesReorderedAndRepeatedMessages() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 4096)
        await h.scheduler.releaseMemory(id: "early")
        await #expect(throws: InferenceError.self) { try await h.scheduler.holdMemory(id: "early", peakMB: 2048) }
        #expect(await h.scheduler.reservations.isEmpty)

        try await h.scheduler.holdMemory(id: "twice", peakMB: 2048)
        try await h.scheduler.holdMemory(id: "twice", peakMB: 2048)
        #expect(await h.scheduler.reservations.count == 1)
        await h.scheduler.releaseMemory(id: "twice")
        await h.scheduler.releaseMemory(id: "twice")
        #expect(await h.scheduler.reservations.isEmpty)
        // 归还之后才到的重复占用
        await #expect(throws: InferenceError.self) { try await h.scheduler.holdMemory(id: "twice", peakMB: 2048) }
        #expect(await h.scheduler.reservations.isEmpty)
        await h.submit("a")
        await drain(h, ["a"])
        await h.finish()
    }

    @Test func voicePreparationGivesUpWhileSpeechIsBusy() async throws {
        let h = try await makeHarness(models: [Self.small], limitMB: 4096)
        let worker = try #require(try await busyWorkers(h, ["a"]).first)
        await #expect(throws: InferenceError.self) {
            try await h.scheduler.holdMemory(id: "clip", peakMB: 2048, timeout: .milliseconds(60))
        }
        #expect(await h.scheduler.reservations.isEmpty)
        #expect(worker.terminateCount == 0)
        try await complete(h, worker)
        await h.finish()
    }

    /// 两条通道都给旁白用得更快时，长时间没用的克隆进程让位；刚用过的不动。
    @Test func idleOtherModelYieldsOnlyAfterLinger() async throws {
        let h = try await makeHarness(models: [Self.large, .base17B], limitMB: 10_240)
        await h.submit("n0")
        await h.submit(clone("c0"))
        await drain(h, ["n0", "c0"])
        #expect(h.launcher.launched.count == 2)
        await h.submit("n1")
        await h.submit("n2")
        #expect(await h.scheduler.status().queued == 1)
        await h.advance(9)
        #expect(h.launcher.launched.count == 2)
        #expect(h.launcher.launched.allSatisfy { $0.terminateCount == 0 })
        // 首块已到：n1 仍在正常合成，不会被当成卡住
        h.launcher.launched[0].emit(.firstAudio(id: "n1"))
        try await Task.sleep(for: .milliseconds(50))
        await h.advance(22)
        #expect(h.launcher.launched[1].terminateCount == 1)
        let second = try #require(await h.launcher.waitForLaunches(3).last)
        second.emitReady()
        try #require(await second.waitForSynthesize(count: 1))
        try await complete(h, second)
        try await complete(h, h.launcher.launched[0])
        #expect(budgetViolations(h, limitMB: 10_240 - MemoryBudget.playbackReserveMB).isEmpty)
        await h.finish()
    }
}
