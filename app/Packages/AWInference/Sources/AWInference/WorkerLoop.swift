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

/// 工作进程主循环：从输入流收帧、往 output 写帧。
/// 注入 TTS 加载器即为 TTS 工作进程（首条消息 load），注入 LLM 加载器即为 LLM 工作进程（首条消息 loadLlm）。
public struct WorkerLoop: Sendable {
    private let input: AsyncStream<Data>
    private let output: @Sendable (Data) -> Void
    private let loader: SynthesizerLoader?
    private let llmLoader: LlmLoader?
    private let peakMemoryMB: @Sendable () -> Int
    private let clock: ContinuousClock

    public init(input: AsyncStream<Data>, output: @escaping @Sendable (Data) -> Void,
                loader: SynthesizerLoader? = nil, llmLoader: LlmLoader? = nil,
                peakMemoryMB: @escaping @Sendable () -> Int = ProcessMemory.peakFootprintMB,
                clock: ContinuousClock = .init()) {
        self.input = input
        self.output = output
        self.loader = loader
        self.llmLoader = llmLoader
        self.peakMemoryMB = peakMemoryMB
        self.clock = clock
    }

    /// 输入流结束（EOF）或收到 shutdown 时返回；返回值作为进程退出码（0 表示正常）。
    public func run() async -> Int32 {
        let core = WorkerCore(output: output, loader: loader, llmLoader: llmLoader,
                              peakMemoryMB: peakMemoryMB, clock: clock)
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
    private enum Engine {
        case tts(any SpeechSynthesizer, ModelID)
        case llm(any JsonGenerator, LlmModelID)
    }

    private struct Running {
        let id: String
        let token: UUID
        let task: Task<Void, Never>
        /// 取消时等任务真正结束才回复（LLM）；false 则立即回复（TTS，沿用 M1）。
        let replyCancelAfterStop: Bool
        /// 已请求取消、正在等任务结束。
        var cancelling = false
    }

    private let output: @Sendable (Data) -> Void
    private let loader: SynthesizerLoader?
    private let llmLoader: LlmLoader?
    private let peakMemoryMB: @Sendable () -> Int
    private let clock: ContinuousClock

    private var engine: Engine?
    private var running: Running?
    private var closed = false
    /// 异步路径（合成完成时连 failed 也发不出去）记下的退出码，由主循环在下一轮检查。
    private(set) var fatalCode: Int32?

    init(output: @escaping @Sendable (Data) -> Void, loader: SynthesizerLoader?, llmLoader: LlmLoader?,
         peakMemoryMB: @escaping @Sendable () -> Int, clock: ContinuousClock) {
        self.output = output
        self.loader = loader
        self.llmLoader = llmLoader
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
        guard let engine else { return await handleFirst(message) }
        switch (message, engine) {
        case (.load, _), (.loadLlm, _):
            return loadFailed("已经加载过模型", code: ExitCode.firstMessageNotLoad)
        case (.synthesize(let job), .tts(let synthesizer, let modelID)):
            return startSynthesis(job, synthesizer: synthesizer, modelID: modelID)
        case (.synthesize(let job), .llm):
            return reportFailure(job.id, InferenceError(.invalidRequest, "LLM 工作进程不能合成语音"))
        case (.complete(let job), .llm(let generator, let modelID)):
            return startCompletion(job, generator: generator, modelID: modelID)
        case (.complete(let job), .tts):
            return reportFailure(job.id, InferenceError(.invalidRequest, "此工作进程不支持 LLM 生成"))
        case (.cancel(let id), _):
            return cancel(id)
        case (.shutdown, _):
            return ExitCode.ok
        }
    }

    private func handleFirst(_ message: SchedulerToWorker) async -> Int32? {
        switch message {
        case .load(let dir, let id):
            guard let loader else { return loadFailed("此工作进程不支持 TTS", code: ExitCode.firstMessageNotLoad) }
            return await loadTts(URL(fileURLWithPath: dir), id, loader)
        case .loadLlm(let dir, let id):
            guard let llmLoader else { return loadFailed("此工作进程不支持 LLM", code: ExitCode.firstMessageNotLoad) }
            return await loadLlm(URL(fileURLWithPath: dir), id, llmLoader)
        default:
            return loadFailed("第一条消息必须是 load", code: ExitCode.firstMessageNotLoad)
        }
    }

    private func loadTts(_ directory: URL, _ id: ModelID, _ loader: SynthesizerLoader) async -> Int32? {
        do {
            let config = try ModelConfig.read(directory: directory)
            let loaded = try await loader(directory, id)
            engine = .tts(loaded, id)
            let ok = send(.ready(voices: config.voices, languages: config.languages, sampleRate: loaded.sampleRate))
            return ok ? nil : ExitCode.protocolError
        } catch {
            return loadFailed(Self.describe(error), code: ExitCode.loadFailed)
        }
    }

    private func loadLlm(_ directory: URL, _ id: LlmModelID, _ loader: LlmLoader) async -> Int32? {
        do {
            engine = .llm(try await loader(directory, id), id)
            return send(.ready(voices: [], languages: [], sampleRate: 0)) ? nil : ExitCode.protocolError
        } catch {
            return loadFailed(Self.describe(error), code: ExitCode.loadFailed)
        }
    }

    /// 发 loadFailed 并以 code 结束；发不出去返回退出码 3。
    private func loadFailed(_ text: String, code: Int32) -> Int32 {
        send(.loadFailed(message: text)) ? code : ExitCode.protocolError
    }

    // MARK: - 执行

    /// 同一时间只执行一个任务；work 在独立任务里跑，完成后回到 actor 发结果。
    private func start(_ id: String, replyCancelAfterStop: Bool = false,
                       work: @escaping @Sendable () async -> WorkerToSchedulerOutcome) -> Int32? {
        if running != nil {
            return reportFailure(id, InferenceError(.invalidRequest, "工作进程正忙，不能同时执行两个任务"))
        }
        let token = UUID()
        let task = Task {
            let outcome = await work()
            self.finish(id: id, token: token, outcome: outcome)
        }
        running = Running(id: id, token: token, task: task, replyCancelAfterStop: replyCancelAfterStop)
        return nil
    }

    private func startSynthesis(_ job: WorkerJob, synthesizer: any SpeechSynthesizer, modelID: ModelID) -> Int32? {
        let clock = self.clock, peak = self.peakMemoryMB
        return start(job.id) {
            let begin = clock.now
            do {
                let samples = try await synthesizer.synthesize(job)
                let metadata = SynthesisMetadata(
                    sampleRate: synthesizer.sampleRate, modelID: modelID,
                    audioSeconds: Double(samples.count) / Double(synthesizer.sampleRate),
                    generationSeconds: Self.seconds(clock.now - begin), workerPeakMemoryMB: peak())
                return .success(.result(id: job.id, metadata: metadata), Self.pcmBytes(samples))
            } catch {
                return .failure(Self.classify(error, as: .synthesisFailed))
            }
        }
    }

    private func startCompletion(_ job: LlmJob, generator: any JsonGenerator, modelID: LlmModelID) -> Int32? {
        let clock = self.clock, peak = self.peakMemoryMB
        return start(job.id, replyCancelAfterStop: true) {
            let begin = clock.now
            do {
                let generation = try await generator.generate(job)
                let metadata = LlmMetadata(
                    modelID: modelID, promptTokens: generation.promptTokens, outputTokens: generation.outputTokens,
                    generationSeconds: Self.seconds(clock.now - begin), workerPeakMemoryMB: peak())
                return .success(.completed(id: job.id, metadata: metadata), Data(generation.text.utf8))
            } catch {
                return .failure(Self.classify(error, as: .generationFailed))
            }
        }
    }

    /// TTS：立即回复已取消（M1 行为）。LLM：只发取消信号，等生成真正停下（finish）再回复，
    /// 这样调度者在此期间仍把进程当作忙，停不下来时由它的 cancelGrace 超时结束进程。
    private func cancel(_ id: String) -> Int32? {
        guard var current = running, current.id == id, !current.cancelling else { return nil }
        current.task.cancel()
        if current.replyCancelAfterStop {
            current.cancelling = true
            running = current
            return nil
        }
        running = nil
        return reportFailure(id, InferenceError(.cancelled, "已取消"))
    }

    private func finish(id: String, token: UUID, outcome: WorkerToSchedulerOutcome) {
        // 已被取消、EOF 关闭或换了任务：结果作废，不再回复。
        guard !closed, let current = running, current.token == token else { return }
        running = nil
        if current.cancelling {
            if let code = reportFailure(id, InferenceError(.cancelled, "已取消")) { fatalCode = code }
            return
        }
        let code: Int32?
        switch outcome {
        case .success(let message, let payload):
            do {
                output(try FrameCodec.encode(message, payload: payload))
                code = nil
            } catch {
                log.error("结果编码失败：\(String(describing: error), privacy: .public)")
                code = reportFailure(id, InferenceError(.synthesisFailed, "结果编码失败：\(error)"))
            }
        case .failure(let error):
            code = reportFailure(id, error)
        }
        if let code { fatalCode = code }
    }

    // MARK: - 工具

    /// 取消 → cancelled；InferenceError 原样；其余按 kind 包装。
    private static func classify(_ error: Error, as kind: InferenceError.Kind) -> InferenceError {
        if error is CancellationError { return InferenceError(.cancelled, "已取消") }
        if let error = error as? InferenceError { return error }
        return InferenceError(kind, describe(error))
    }

    private static func seconds(_ d: Duration) -> Double {
        Double(d.components.seconds) + Double(d.components.attoseconds) / 1e18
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

/// 一个任务的结局：要发的消息 + 负载，或要上报的错误。
private enum WorkerToSchedulerOutcome: Sendable {
    case success(WorkerToScheduler, Data)
    case failure(InferenceError)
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
