// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import MLXGuidedGeneration
import MLXLMCommon

/// 约束解码：用 JSON Schema 约束每一步的 token，输出必然符合 schema。
/// 句数也写进 schema（segments 的 minItems = maxItems = 句数）。
enum Guided {
    /// 约束用的 schema。和 scripts/fixtures/casting/schema.json 同一套字段，另外：
    /// - 用字符串按固定顺序写出：XGrammar 按 properties 的书写顺序生成，
    ///   经 JSONSerialization 往返会丢掉顺序，模型就可能先写 speaker、最后才写 index，准确率大跌；
    /// - segments 的 minItems = maxItems = 句数；
    /// - 用 anyOf 规定“旁白的 speaker 必须是 null，台词的 speaker 必须是字符串”。
    static func schema(count: Int) -> String {
        let emotions = #"["neutral","happy","sad","angry","fear","surprise","tender","serious"]"#
        func segment(kind: String, speaker: String) -> String {
            #"{"type":"object","additionalProperties":false,"required":["index","kind","speaker","emotion","confidence"],"properties":{"index":{"type":"integer","minimum":0},"kind":{"const":"\#(kind)"},"speaker":\#(speaker),"emotion":{"enum":\#(emotions)},"confidence":{"type":"number","minimum":0,"maximum":1}}}"#
        }
        let narration = segment(kind: "narration", speaker: #"{"type":"null"}"#)
        let dialogue = segment(kind: "dialogue", speaker: #"{"type":"string","minLength":1}"#)
        let character = #"{"type":"object","additionalProperties":false,"required":["name","aliases","gender","age_hint"],"properties":{"name":{"type":"string"},"aliases":{"type":"array","items":{"type":"string"}},"gender":{"enum":["male","female","unknown"]},"age_hint":{"enum":["child","young","adult","elder","unknown"]}}}"#
        return #"{"type":"object","additionalProperties":false,"required":["segments","characters"],"properties":{"segments":{"type":"array","minItems":\#(count),"maxItems":\#(count),"items":{"anyOf":[\#(narration),\#(dialogue)]}},"characters":{"type":"array","items":\#(character)}}}"#
    }

    /// turns 是 (role, content)，role 为 "user" 或 "assistant"（Chat.Message 不是 Sendable，进闭包后再构造）。
    static func respond(_ container: ModelContainer, turns: [(role: String, content: String)], schema: String,
                        temperature: Float, maxTokens: Int) async throws -> String {
        try await container.perform { context in
            let messages: [Chat.Message] = turns.map { $0.role == "user" ? .user($0.content) : .assistant($0.content) }
            let tokenizer = context.tokenizer
            let vocab = TokenizerVocabExtractor.extractForGrammar(from: tokenizer)
            let grammarTokenizer = try GrammarTokenizer(
                vocab: vocab.vocab, vocabType: vocab.vocabType, eosTokenId: Int32(tokenizer.eosTokenId ?? 0))
            let constraint = try GrammarConstraint(
                tokenizer: grammarTokenizer, jsonSchema: schema, fastForward: true, hostTokenizer: tokenizer)
            let input = try await context.processor.prepare(
                input: UserInput(chat: messages, additionalContext: ["enable_thinking": false]))
            var output = ""
            _ = try GuidedGenerationLoop.run(
                input: input, context: context, constraint: constraint,
                maxTokens: maxTokens, vocabSize: grammarTokenizer.vocabSize,
                logitSampler: CategoricalSampler(temperature: temperature)
            ) { delta in
                output += delta
                return true
            }
            return output
        }
    }
}
