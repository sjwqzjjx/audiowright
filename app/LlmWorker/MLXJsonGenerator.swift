// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import MLXGuidedGeneration
import MLXHuggingFace
import MLXLLM
import MLXLMCommon
import Tokenizers
import AWInference
import AWInferenceProtocol
import AWWorkerProtocol

/// MLX 后端：Qwen3 + XGrammar 约束解码，输出必然符合 schema。
///
/// - schema 原样交给 XGrammar（按书写顺序生成字段），这里不解析它；
/// - 关闭思考（enable_thinking = false）；
/// - 达到 maxTokens 仍未闭合时报 generationFailed，不返回半截 JSON；
/// - 任务被取消时下一个 token 就停，抛 CancellationError。
///
/// ModelContainer 自己串行化访问；WorkerLoop 也保证同一时间只有一个生成。
final class MLXJsonGenerator: JsonGenerator, @unchecked Sendable {
    private let container: ModelContainer
    /// 由模型词表构造，加载时算一次（每次请求重建要几百毫秒）。
    private let grammarTokenizer: GrammarTokenizer

    private init(container: ModelContainer, grammarTokenizer: GrammarTokenizer) {
        self.container = container
        self.grammarTokenizer = grammarTokenizer
    }

    /// 从本地 HF 快照目录加载。
    static func load(directory: URL, modelID: LlmModelID) async throws -> any JsonGenerator {
        let container = try await loadModelContainer(from: directory, using: #huggingFaceTokenizerLoader())
        let grammarTokenizer = try await container.perform { context in
            let tokenizer = context.tokenizer
            // 0 是真实存在的 token：没有 eos 时不能拿它兜底，直接判为加载失败
            guard let eos = tokenizer.eosTokenId else {
                throw InferenceError(.modelLoadFailed, "\(modelID.rawValue) 的分词器没有 eos token")
            }
            let vocab = TokenizerVocabExtractor.extractForGrammar(from: tokenizer)
            return try GrammarTokenizer(vocab: vocab.vocab, vocabType: vocab.vocabType, eosTokenId: Int32(eos))
        }
        return MLXJsonGenerator(container: container, grammarTokenizer: grammarTokenizer)
    }

    func generate(_ job: LlmJob) async throws -> LlmGeneration {
        let grammarTokenizer = self.grammarTokenizer
        do {
            return try await container.perform { context in
                let constraint = try GrammarConstraint(tokenizer: grammarTokenizer, jsonSchema: job.schemaJSON,
                                                       fastForward: true, hostTokenizer: context.tokenizer)
                var messages: [Chat.Message] = []
                if !job.system.isEmpty { messages.append(.system(job.system)) }
                messages.append(.user(job.user))
                let input = try await context.processor.prepare(
                    input: UserInput(chat: messages, additionalContext: ["enable_thinking": false]))
                let sampler: any LogitSampler = job.temperature <= 0
                    ? ArgMaxSampler()
                    : CategoricalSampler(temperature: Float(job.temperature), seed: job.seed)
                var output = ""
                let count = try GuidedGenerationLoop.run(
                    input: input, context: context, constraint: constraint, maxTokens: job.maxTokens,
                    vocabSize: grammarTokenizer.vocabSize, logitSampler: sampler
                ) { delta in
                    output += delta
                    // run 是同步循环，只有回调返回 false 才会停；perform 的闭包跑在调用方任务里，能看到取消
                    return !Task.isCancelled
                }
                try Task.checkCancellation()
                return LlmGeneration(text: output, promptTokens: input.text.tokens.size, outputTokens: count)
            }
        } catch GuidedGenerationError.incompleteOutput {
            throw InferenceError(.generationFailed, "输出达到 maxTokens（\(job.maxTokens)）仍未结束")
        }
    }
}
