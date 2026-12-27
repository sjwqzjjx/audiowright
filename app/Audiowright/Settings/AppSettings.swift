// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import AWInferenceProtocol
import Foundation
import Observation

/// 用户偏好：配色、深浅、项目目录、推理设置等，存 UserDefaults。
/// 推理三项沿用 InferenceSettings 的键（推理服务配置从同一处读）。
@Observable
@MainActor
final class AppSettings {
    static let themeKey = "aw.themeID"
    static let darkKey = "aw.isDark"
    nonisolated static let projectsKey = "aw.projectsDirectory"
    nonisolated static let voiceVaultKey = "aw.voiceVault"
    nonisolated static let soundLibraryKey = "aw.soundLibrary"
    static let lastNavKey = "aw.lastNav"
    static let autoScrollKey = "aw.autoScroll"
    static let launchShelfKey = "aw.launchToShelf"
    static let exportKey = "aw.exportDirectory"
    static let openAIBaseURLKey = "aw.casting.openai.baseURL"
    static let openAIModelKey = "aw.casting.openai.model"
    static let castingParallelKey = "aw.casting.openai.parallel"
    static let volcEndpointKey = "aw.volc.endpoint"
    static let volcClusterKey = "aw.volc.cluster"
    static let volcPriceKey = "aw.volc.priceMicroPer10k"
    static let localOnlyKey = "aw.cloud.localOnly"
    static let spendLimitKey = "aw.cloud.spendLimitMicro"

    @ObservationIgnored let defaults: UserDefaults
    @ObservationIgnored private let persist: Bool

    var themeID: String { didSet { save(themeID, Self.themeKey) } }
    var isDark: Bool { didSet { save(isDark, Self.darkKey) } }
    var projectsDirectory: URL {
        didSet {
            // 声音库没单独选过位置时按项目目录定位：先把现在的位置记下来，换了项目目录也找得到。
            save(voiceVault.path, Self.voiceVaultKey)
            save(projectsDirectory.path, Self.projectsKey)
        }
    }
    /// 所有书共用的声音库。
    var voiceVault: URL { didSet { save(voiceVault.path, Self.voiceVaultKey) } }
    /// 所有书共用的素材库。
    var soundLibrary: URL { didSet { save(soundLibrary.path, Self.soundLibraryKey) } }
    var keepReadyAudio: Bool { didSet { save(keepReadyAudio, "aw.voice.keepReady") } }
    var preferSmall: Bool { didSet { save(preferSmall, "aw.voice.preferSmall") } }
    /// nil 表示用默认（AW_MODELS_DIR 或 Application Support/Audiowright/models）。
    var modelsDirectory: String? { didSet { save(modelsDirectory, InferenceSettings.modelsDirectoryKey) } }
    var memoryLimitMB: Int? { didSet { save(memoryLimitMB, InferenceSettings.memoryLimitKey) } }
    var maxLanes: Int? { didSet { save(maxLanes, InferenceSettings.maxLanesKey) } }
    var lastNav: String? { didSet { save(lastNav, Self.lastNavKey) } }
    var autoScroll: Bool { didSet { save(autoScroll, Self.autoScrollKey) } }
    /// 启动时总是打开书架；false 表示回到上次的页面。
    var launchToShelf: Bool { didSet { save(launchToShelf, Self.launchShelfKey) } }
    /// 导出面板上次选的输出目录。
    var exportDirectory: URL { didSet { save(exportDirectory.path, Self.exportKey) } }
    /// 选角用的 OpenAI 兼容接口地址（不含 /chat/completions）与模型 id；API Key 由 CredentialStore 保存。
    var openAIBaseURL: String { didSet { save(openAIBaseURL, Self.openAIBaseURLKey) } }
    var openAIModel: String { didSet { save(openAIModel, Self.openAIModelKey) } }
    /// 选角最多同时判几章；nil 为自动。
    var castingParallel: Int? { didSet { save(castingParallel, Self.castingParallelKey) } }
    /// 火山引擎接口地址与集群；appid、access token 在钥匙串。
    var volcEndpoint: String { didSet { save(volcEndpoint, Self.volcEndpointKey) } }
    var volcCluster: String { didSet { save(volcCluster, Self.volcClusterKey) } }
    /// 单价：微元 / 万字符。
    var volcPriceMicro: UInt64 { didSet { save(Int(clamping: volcPriceMicro), Self.volcPriceKey) } }
    /// 只用本机：云端声音一律不合成，下拉列表也不列。
    var localOnly: Bool { didSet { save(localOnly, Self.localOnlyKey) } }
    /// 每本书的云端消费上限（微元）；nil 不限。打开书时写进项目，渲染器按它停。
    var cloudSpendLimitMicro: UInt64? {
        didSet { save(cloudSpendLimitMicro.map { Int(clamping: $0) }, Self.spendLimitKey) }
    }

    /// persist 为 false 时只改内存（界面冒烟用，不写用户偏好）。
    init(defaults: UserDefaults = .standard, persist: Bool = true) {
        self.defaults = defaults
        // 已统一由地址和模型名决定接口，保留原有配置和密钥。
        if persist { defaults.removeObject(forKey: "aw.casting.engine") }
        self.persist = persist
        themeID = ThemePreset.find(defaults.string(forKey: Self.themeKey))?.id ?? ThemePreset.graphite.id
        isDark = defaults.object(forKey: Self.darkKey) as? Bool ?? true
        projectsDirectory = Self.savedProjectsDirectory(defaults)
        voiceVault = Self.savedVoiceVault(defaults)
        soundLibrary = Self.savedSoundLibrary(defaults)
        keepReadyAudio = defaults.bool(forKey: "aw.voice.keepReady")
        preferSmall = defaults.bool(forKey: "aw.voice.preferSmall")
        modelsDirectory = defaults.string(forKey: InferenceSettings.modelsDirectoryKey)
        memoryLimitMB = defaults.object(forKey: InferenceSettings.memoryLimitKey) as? Int
        maxLanes = defaults.object(forKey: InferenceSettings.maxLanesKey) as? Int
        lastNav = defaults.string(forKey: Self.lastNavKey)
        autoScroll = defaults.object(forKey: Self.autoScrollKey) as? Bool ?? true
        launchToShelf = defaults.object(forKey: Self.launchShelfKey) as? Bool ?? false
        exportDirectory = defaults.string(forKey: Self.exportKey).map { URL(fileURLWithPath: $0, isDirectory: true) }
            ?? Self.defaultExportDirectory
        openAIBaseURL = defaults.string(forKey: Self.openAIBaseURLKey) ?? ""
        openAIModel = defaults.string(forKey: Self.openAIModelKey) ?? ""
        castingParallel = defaults.object(forKey: Self.castingParallelKey) as? Int
        volcEndpoint = defaults.string(forKey: Self.volcEndpointKey) ?? ""
        volcCluster = defaults.string(forKey: Self.volcClusterKey) ?? "volcano_tts"
        volcPriceMicro = (defaults.object(forKey: Self.volcPriceKey) as? Int).map { UInt64(max($0, 0)) }
            ?? volcDefaultPriceMicroYuanPer10kChars()
        localOnly = defaults.object(forKey: Self.localOnlyKey) as? Bool ?? false
        cloudSpendLimitMicro = (defaults.object(forKey: Self.spendLimitKey) as? Int).map { UInt64(max($0, 0)) }
    }

    nonisolated static func savedProjectsDirectory(_ defaults: UserDefaults = .standard) -> URL {
        defaults.string(forKey: projectsKey).map { URL(fileURLWithPath: $0) } ?? defaultProjectsDirectory
    }

    /// 声音库按它定位，可在任意线程读。没单独选过时在项目目录里。
    nonisolated static func savedVoiceVault(_ defaults: UserDefaults = .standard) -> URL {
        defaults.string(forKey: voiceVaultKey).map { URL(fileURLWithPath: $0, isDirectory: true) }
            ?? VoiceVault.location(in: savedProjectsDirectory(defaults))
    }

    /// 素材库按它定位，可在任意线程读。
    nonisolated static func savedSoundLibrary(_ defaults: UserDefaults = .standard) -> URL {
        defaults.string(forKey: soundLibraryKey).map { URL(fileURLWithPath: $0, isDirectory: true) } ?? defaultSoundLibrary
    }

    nonisolated static var defaultSoundLibrary: URL {
        URL.applicationSupportDirectory.appending(path: "Audiowright/SoundLibrary", directoryHint: .isDirectory)
    }

    nonisolated static var defaultProjectsDirectory: URL {
        let docs = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first
            ?? URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent("Documents")
        return docs.appendingPathComponent("Audiowright", isDirectory: true)
    }

    /// ~/Music/Audiowright
    static var defaultExportDirectory: URL {
        let music = FileManager.default.urls(for: .musicDirectory, in: .userDomainMask).first
            ?? URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent("Music")
        return music.appendingPathComponent("Audiowright", isDirectory: true)
    }

    var theme: ThemePreset { ThemePreset.find(themeID) ?? .graphite }
    var palette: Palette { theme.palette(dark: isDark) }

    /// 推理服务配置（规则同 InferenceConfiguration，值取这里，冒烟不持久化时也一致）。
    var serviceConfig: ServiceConfig {
        var config = ServiceConfig(
            modelsRoot: InferenceConfiguration.modelsRoot(userValue: modelsDirectory),
            memoryLimitMB: InferenceSettings.effectiveMemoryLimitMB(
                userValue: memoryLimitMB, physicalMemoryBytes: ProcessInfo.processInfo.physicalMemory),
            maxLanes: InferenceSettings.effectiveMaxLanes(userValue: maxLanes))
        config.preferSmall = preferSmall ? true : nil
        return config
    }

    /// 用户选过模型目录，或用环境变量指定过。没选过时下载前必须先选，不默认写进启动磁盘。
    var hasChosenModelsDirectory: Bool {
        let environment = ProcessInfo.processInfo.environment[InferenceSettings.modelsDirectoryEnvironmentKey] ?? ""
        return !environment.isEmpty || modelsDirectory?.isEmpty == false
    }

    var renderProfile: RenderProfile { RenderProfile.make(config: serviceConfig) }

    private func save(_ value: Any?, _ key: String) {
        guard persist else { return }
        if let value { defaults.set(value, forKey: key) } else { defaults.removeObject(forKey: key) }
    }
}
