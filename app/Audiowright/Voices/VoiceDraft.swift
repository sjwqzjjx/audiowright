// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import AWInference
import AWInferenceProtocol
import Foundation
import Observation

struct VoiceSample: Identifiable {
    let id = UUID()
    let prompt: String
    let text: String
    let language: String
    let pcm: Data
}

@MainActor @Observable
final class VoiceDraft {
    var prompt = "三十多岁的女性旁白，温暖、沉稳、吐字清楚"
    var language = "zh"
    var name = ""
    var transcript = "" { didSet { if transcript != oldValue { reviewed = false } } }
    var reviewed = false
    var owner = ""
    var license = ""
    var authorized = false
    var proof: Data?
    var statement = VoiceVault.makeStatement()
    var declaration: VoiceConsent?
    var report: ReferenceReport?
    var original: Data?
    var source = ""
    private(set) var recordedHere = false
    var replacement: String?
    var candidates: [VoiceSample] = []
    var selected: VoiceSample?
    var audio: Data? { selected?.pcm ?? report?.pcm }
    var consent: VoiceConsent? {
        if let selected { return .designed(prompt: selected.prompt, model: ModelID.voiceDesign17B.rawValue) }
        if let declaration { return declaration }
        guard authorized, let proof, !owner.isEmpty, !license.isEmpty else { return nil }
        return .authorized(owner: owner, license: license, proof: proof)
    }

    func clearReference() {
        reviewed = false
        transcript = ""
        source = ""
        recordedHere = false
        original = nil
        selected = nil
        report = nil
        statement = VoiceVault.makeStatement()
        declaration = nil
        proof = nil
        authorized = false
        owner = ""
        license = ""
    }

    func choose(_ candidate: VoiceSample) {
        clearReference()
        selected = candidate
        transcript = candidate.text
        source = "VoiceDesign"
        language = candidate.language
        original = WAV.float32(candidate.pcm, sampleRate: 24_000)
    }

    func fromCharacter(_ role: CharacterInfo) {
        let gender = switch role.gender { case .male: "男声"; case .female: "女声"; case .unknown: "自然人声" }
        let age = switch role.age {
        case .child: "童年"; case .young: "青年"; case .adult: "中年"; case .elder: "老年"; case .unknown: ""
        }
        name = role.name
        prompt = [age + gender, String(role.description.prefix(300)), "语速自然，吐字清晰"].filter { !$0.isEmpty }.joined(separator: "，")
    }

    func generate(client: InferenceClient, progress: (String) -> Void) async throws {
        let prompt = self.prompt.trimmingCharacters(in: .whitespacesAndNewlines)
        let language = self.language
        let text = VoiceCatalog.sampleText(language: language)
        guard !prompt.isEmpty else { throw StudioFailure("请先填写声音描述。") }
        candidates.removeAll()
        let seed = UInt64.random(in: 1...UInt64(UInt32.max) - 3)
        for i in 0..<3 {
            try Task.checkCancellation()
            progress("正在生成候选 \(i + 1) / 3")
            let request = SynthesisRequest(id: UUID().uuidString, text: text, voice: "",
                                           language: language == "zh" ? "chinese" : "english",
                                           seed: seed + UInt64(i), model: .voiceDesign17B,
                                           designPrompt: prompt, foreground: true)
            let audio = try await client.synthesize(request)
            try Task.checkCancellation()
            guard audio.metadata.sampleRate == 24_000, !audio.pcm.isEmpty,
                  audio.pcm.count <= SynthesisRequest.maxReferenceBytes else {
                throw StudioFailure("生成的样音格式或长度不适合克隆，请调整描述后重试。")
            }
            candidates.append(VoiceSample(prompt: prompt, text: text, language: language, pcm: audio.pcm))
        }
    }

    func load(_ url: URL, root: URL, recorded: Bool) async throws {
        clearReference()
        let language = language
        let (bytes, report) = try await VoiceCapture.process(url, root: root)
        let text = try await VoiceCapture.transcribe(WAV.float32(report.pcm, sampleRate: 24_000),
                                                     language: language, root: root)
        // 停止后迟到的结果不能覆盖新的草稿。
        try Task.checkCancellation()
        recordedHere = recorded
        source = recorded ? "现场录音" : url.lastPathComponent
        original = bytes
        self.report = report
        transcript = text
    }

    func verify(_ url: URL, root: URL) async throws {
        declaration = nil
        let challenge = statement
        let bytes = try VoiceCapture.read(url, limit: 16 * 1_048_576)
        let text = try await VoiceCapture.transcribe(bytes, language: "zh", root: root)
        try Task.checkCancellation()
        guard challenge == statement, VoiceChallenge.matches(text, code: String(challenge.suffix(6))) else {
            statement = VoiceVault.makeStatement()
            throw StudioFailure("声明不匹配，识别为「\(text)」。请重新朗读新声明，数字逐个念。")
        }
        declaration = .recorded(statement: challenge, recognized: text, recording: bytes)
    }

    func preview(client: InferenceClient, language: String) async throws -> Data {
        guard let original, let audio, let consent, reviewed else { throw VoiceVaultError.consent }
        let request = SynthesisRequest(id: UUID().uuidString, text: VoiceCatalog.sampleText(language: language),
                                       voice: "", language: language == "zh" ? "chinese" : "english",
                                       seed: 1, referencePCM: audio, referenceText: transcript, foreground: true)
        // 原件最大 128 MB，摘要计算不能占住主线程。
        let check = { @Sendable in try VoiceVault.shared.validateDraft(original: original, pcm: audio, consent: consent) }
        try await Task.detached(operation: check).value
        let output = try await client.synthesize(request)
        try Task.checkCancellation()
        try await Task.detached(operation: check).value
        try Task.checkCancellation()
        return output.pcm
    }

    func save() async throws -> VoiceRecord {
        guard let original, let pcm = audio, let consent, reviewed else { throw VoiceVaultError.consent }
        let name = name, source = source, text = transcript, lang = language, replacing = replacement
        return try await Task.detached {
            try VoiceVault.shared.save(name: name, language: lang, source: source, original: original,
                                       pcm: pcm, transcript: text, consent: consent, replacing: replacing)
        }.value
    }
}
