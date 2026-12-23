// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import os
import AWInferenceProtocol
import AWWorkerProtocol

private let log = Logger(subsystem: "org.audiowright.inference", category: "WorkerLoop")

/// 退出码约定。
private enum ExitCode {
    static let ok: Int32 = 0
    static let loadFailed: Int32 = 1
    static let firstMessageNotLoad: Int32 = 2
    static let protocolError: Int32 = 3
}

/// 工作进程主循环：从输入流收帧、往 output 写帧，合成器由 loader 注入。
public struct WorkerLoop: Sendable {
    private let input: AsyncStream<Data>
    private let output: @Sendable (Data) -> Void
    private let loader: SynthesizerLoader
    private let peakMemoryMB: @Sendable () -> Int
    private let clock: ContinuousClock

    public init(input: AsyncStream<Data>, output: @escaping @Sendable (Data) -> Void,
                loader: @escaping SynthesizerLoader,
                peakMemoryMB: @escaping @Sendable () -> Int = ProcessMemory.peakFootprintMB,
                clock: ContinuousClock = .init()) {
        self.input = input
        self.output = output
        self.loader = loader
        self.peakMemoryMB = peakMemoryMB
        self.clock = clock
    }

    /// 输入流结束（EOF）或收到 shutdown 时返回；返回值作为进程退出码（0 表示正常）。
    public func run() async -> Int32 {
        let core = WorkerCore(output: output, loader: loader, peakMemoryMB: peakMemoryMB, clock: clock)
        var decoder = FrameDecoder()
        for await chunk in input {
            let frames: [Frame]
            do {
                frames = try decoder.append(chunk)
            } catch {
                log.error("输入帧非法：\(String(describing: error), privacy: .public)")
                await core.close()
                return ExitCode.protocolError
            }
            for frame in frames {
                if let code = await core.handle(frame) {
                    await core.close()
                    return code
                }
            }
            if let code = await core.fatalCode {
                await core.close()
                return code
            }
        }
        await core.close()
        if decoder.hasPartialFrame {
            log.error("输入在帧中间结束")
            return ExitCode.protocolError
        }
        return await core.fatalCode ?? ExitCode.ok
    }
}

/// 所有状态和输出都在这个 actor 里串行，保证帧不交错。
private actor WorkerCore {
    private struct Running {
        let job: WorkerJob
        let token: UUID
        let task: Task<Void, Never>
        var reportedFirstAudio = false
    }

    private let output: @Sendable (Data) -> Void
    private let loader: SynthesizerLoader
    private let peakMemoryMB: @Sendable () -> Int
    private let clock: ContinuousClock

    private var synthesizer: (any SpeechSynthesizer)?
    private var modelID: ModelID?
    private var running: Running?
    private var closed = false
    /// 异步路径（合成完成时连 failed 也发不出去）记下的退出码，由主循环在下一轮检查。
    private(set) var fatalCode: Int32?

    init(output: @escaping @Sendable (Data) -> Void, loader: @escaping SynthesizerLoader,
         peakMemoryMB: @escaping @Sendable () -> Int, clock: ContinuousClock) {
        self.output = output
        self.loader = loader
        self.peakMemoryMB = peakMemoryMB
        self.clock = clock
    }

    func close() {
        closed = true
        running?.task.cancel()
        running = nil
    }

    /// 返回非 nil 表示主循环应以该退出码结束。
    func handle(_ frame: Frame) async -> Int32? {
        let message: SchedulerToWorker
        do {
            message = try FrameCodec.decode(SchedulerToWorker.self, from: frame)
        } catch {
            log.error("消息解析失败：\(String(describing: error), privacy: .public)")
            return ExitCode.protocolError
        }
        guard synthesizer != nil else { return await handleFirst(message) }
        switch message {
        case .load:
            return send(.loadFailed(message: "已经加载过模型")) ? ExitCode.firstMessageNotLoad : ExitCode.protocolError
        case .synthesize(let job):
            return startSynthesis(job)
        case .cancel(let id):
            // 取消是协作式的，合成器真正返回前仍占着模型，不能提前确认或接收下一句。
            if running?.job.id == id { running?.task.cancel() }
            return nil
        case .transcribe:
            return ExitCode.protocolError
        case .shutdown:
            return ExitCode.ok
        }
    }

    private func handleFirst(_ message: SchedulerToWorker) async -> Int32? {
        guard case .load(let dir, let id) = message else {
            return send(.loadFailed(message: "第一条消息必须是 load")) ? ExitCode.firstMessageNotLoad : ExitCode.protocolError
        }
        let directory = URL(fileURLWithPath: dir, isDirectory: true)
        do {
            let config = try ModelConfig.read(directory: directory, modelID: id)
            let loaded = try await loader(directory, id)
            synthesizer = loaded
            modelID = id
            let ok = send(.ready(voices: config.voices, languages: config.languages, sampleRate: loaded.sampleRate))
            return ok ? nil : ExitCode.protocolError
        } catch {
            let text = (error as? InferenceError)?.message ?? String(describing: error)
            return send(.loadFailed(message: text)) ? ExitCode.loadFailed : ExitCode.protocolError
        }
    }

    private func startSynthesis(_ raw: WorkerJob) -> Int32? {
        guard let synthesizer, let modelID else { return nil }
        if running != nil {
            return reportFailure(raw.id, InferenceError(.invalidRequest, "工作进程正忙，不能同时合成两个任务"))
        }
        let job: WorkerJob
        do throws(InferenceError) {
            job = try raw.validated(for: modelID)
        } catch {
            return reportFailure(raw.id, error)
        }
        let token = UUID()
        let start = clock.now
        let task = Task { [clock] in
            let outcome: Result<[Float], Error>
            do {
                outcome = .success(try await synthesizer.synthesize(job) {
                    await self.reportFirstAudio(token: token)
                })
            } catch {
                outcome = .failure(error)
            }
            let elapsed = clock.now - start
            self.finish(job: job, token: token, sampleRate: synthesizer.sampleRate,
                              outcome: outcome, elapsed: elapsed)
        }
        running = Running(job: job, token: token, task: task)
        return nil
    }

    private func reportFirstAudio(token: UUID) {
        guard !closed, let current = running, current.token == token,
              !current.task.isCancelled, !current.reportedFirstAudio else { return }
        running?.reportedFirstAudio = true
        _ = send(.firstAudio(id: current.job.id))
    }

    private func finish(job: WorkerJob, token: UUID, sampleRate: Int,
                        outcome: Result<[Float], Error>, elapsed: Duration) {
        // EOF 关闭或换了任务：结果作废，不再回复。
        guard !closed, let current = running, current.token == token else { return }
        running = nil
        // 合成器可能忽略取消，甚至返回成功；此时也只回复一次取消。
        if current.task.isCancelled {
            fatalCode = reportFailure(job.id, InferenceError(.cancelled, "已取消"))
            return
        }
        let code: Int32?
        switch outcome {
        case .success(let samples):
            code = sendResult(job: job, samples: samples, sampleRate: sampleRate, elapsed: elapsed)
        case .failure(is CancellationError):
            code = reportFailure(job.id, InferenceError(.cancelled, "已取消"))
        case .failure(let error):
            code = reportFailure(job.id, InferenceError(.synthesisFailed, Self.describe(error)))
        }
        if let code { fatalCode = code }
    }

    private func sendResult(job: WorkerJob, samples: [Float], sampleRate: Int, elapsed: Duration) -> Int32? {
        guard let modelID else { return nil }
        let seconds = Double(elapsed.components.seconds) + Double(elapsed.components.attoseconds) / 1e18
        let metadata = SynthesisMetadata(
            sampleRate: sampleRate, modelID: modelID,
            audioSeconds: Double(samples.count) / Double(sampleRate),
            generationSeconds: seconds, workerPeakMemoryMB: peakMemoryMB())
        do {
            output(try FrameCodec.encode(WorkerToScheduler.result(id: job.id, metadata: metadata),
                                         payload: Self.pcmBytes(samples)))
            return nil
        } catch {
            log.error("result 编码失败：\(String(describing: error), privacy: .public)")
            return reportFailure(job.id, InferenceError(.synthesisFailed, "结果编码失败：\(error)"))
        }
    }

    /// 小端 Float32 字节（Apple Silicon 本身是小端，显式转换保证协议不依赖平台）。
    private static func pcmBytes(_ samples: [Float]) -> Data {
        var data = Data(capacity: samples.count * 4)
        for sample in samples {
            withUnsafeBytes(of: sample.bitPattern.littleEndian) { data.append(contentsOf: $0) }
        }
        return data
    }

    private static func describe(_ error: Error) -> String {
        let text = (error as? InferenceError)?.message ?? String(describing: error)
        return String(text.prefix(4096))
    }

    /// 发 failed；发不出去返回退出码 3。
    private func reportFailure(_ id: String, _ error: InferenceError) -> Int32? {
        send(.failed(id: id, error: error)) ? nil : ExitCode.protocolError
    }

    private func send(_ message: WorkerToScheduler) -> Bool {
        do {
            output(try FrameCodec.encode(message))
            return true
        } catch {
            log.error("消息编码失败：\(String(describing: error), privacy: .public)")
            return false
        }
    }
}

extension FileHandle {
    /// 用 readabilityHandler 读取；读到空 Data 即 EOF，结束流。
    public func chunkStream() -> AsyncStream<Data> {
        AsyncStream { continuation in
            readabilityHandler = { handle in
                let data = handle.availableData
                if data.isEmpty {
                    handle.readabilityHandler = nil
                    continuation.finish()
                } else {
                    continuation.yield(data)
                }
            }
            continuation.onTermination = { [self] _ in readabilityHandler = nil }
        }
    }
}
