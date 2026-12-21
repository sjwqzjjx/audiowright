// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

/// M2 段 D 的界面冒烟：用假选角 LLM 驱动真实的选角流程，云端凭据放内存。
extension SmokeFixture {
    /// 运行中页面让假 LLM 第 1 次调用之后一直等着。
    nonisolated(unsafe) static var castingHoldAfter: Int?

    static func castingEngine() -> any LlmEngine {
        ScriptedCastingLlm(holdAfter: castingHoldAfter, delay: .milliseconds(150))
    }

    static func openCasting(_ page: SmokePage, _ model: AppModel) async {
        if page == .castingRunning { castingHoldAfter = 2 }
        if page == .consent {
            model.settings.castingEngine = CastingEngineChoice.openAI.rawValue
            model.settings.openAIBaseURL = "https://llm.example.com/v1"
            model.settings.openAIModel = "example-model"
        }
        if page == .costConfirm || page == .spendConfirm {
            model.settings.volcEndpoint = "https://tts.example.com/api/v1/tts"
            try? model.credentials.setSecret("smoke-app", name: CredentialName.volcAppID)
            try? model.credentials.setSecret("smoke-token", name: CredentialName.volcToken)
            model.settings.cloudSpendLimitMicro = 20_000_000
        }
        guard let (url, _) = await create("青崖录", text: SmokeBooks.volumes) else { return }
        await model.open(url: url)
        guard let store = model.project, let casting = model.casting else { return }
        model.inspectorTab = .casting
        switch page {
        case .castingEmpty:
            break
        case .castingRunning:
            await model.beginCasting()
            for _ in 0..<100 where casting.done == 0 { try? await Task.sleep(for: .milliseconds(100)) }
        case .castingReview:
            await runCasting(model, casting)
        case .consent:
            await model.beginCasting()
        case .castingRoles:
            await runCasting(model, casting)
            await model.applyCasting()
        case .speakers, .emotionDisabled, .costConfirm, .cloudBlocked, .stalled, .spendConfirm:
            await runCasting(model, casting)
            await model.applyCasting()
            model.inspectorTab = .settings
            await afterApply(page, model, store)
        default:
            break
        }
    }

    private static func runCasting(_ model: AppModel, _ casting: CastingStore) async {
        await model.beginCasting()
        for _ in 0..<300 where casting.phase != .review { try? await Task.sleep(for: .milliseconds(100)) }
    }

    private static func afterApply(_ page: SmokePage, _ model: AppModel, _ store: ProjectStore) async {
        let plainCloud = voiceCatalog().first { $0.engine == .volc && !$0.supportsEmotion }?.id
        let dialogue = store.segments.filter { $0.kind == .dialogue }
        switch page {
        case .emotionDisabled:
            guard let line = dialogue.first, let plainCloud else { return }
            await store.setVoiceOverride(line.id, plainCloud)
            store.selectedSegmentID = line.id
            store.expandedSegmentID = line.id
        case .costConfirm:
            if let su = store.characters.first(where: { $0.name == "苏晚" }), let plainCloud {
                await store.setCharacterVoice(su.id, plainCloud)
            }
            await model.generateBook()
        case .spendConfirm:
            // 不经“生成有声书”的费用确认直接排队：渲染器停在费用闸门前，横幅请用户查看费用
            if let su = store.characters.first(where: { $0.name == "苏晚" }), let plainCloud {
                await store.setCharacterVoice(su.id, plainCloud)
            }
            await model.renderer?.enqueueBook()
            for _ in 0..<100 where model.renderer?.spendLimitMessage == nil { try? await Task.sleep(for: .milliseconds(100)) }
        case .cloudBlocked:
            if let su = store.characters.first(where: { $0.name == "苏晚" }), let plainCloud {
                await store.setCharacterVoice(su.id, plainCloud)
            }
            await model.renderer?.enqueueBook()
            for _ in 0..<100 where model.renderer?.cloudBlock == nil { try? await Task.sleep(for: .milliseconds(100)) }
        case .stalled:
            // 真实阈值是分钟级：冒烟先停下渲染、等在飞的句子回来，再直接置上状态看横幅的样子
            model.renderer?.pause()
            try? await Task.sleep(for: .seconds(2))
            model.renderer?.stalledSinceMs = 12 * 60_000
        default:
            break
        }
    }
}
