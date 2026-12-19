// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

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
    static let projectsKey = "aw.projectsDirectory"
    static let lastNavKey = "aw.lastNav"
    static let autoScrollKey = "aw.autoScroll"
    static let launchShelfKey = "aw.launchToShelf"
    static let exportKey = "aw.exportDirectory"

    @ObservationIgnored let defaults: UserDefaults
    @ObservationIgnored private let persist: Bool

    var themeID: String { didSet { save(themeID, Self.themeKey) } }
    var isDark: Bool { didSet { save(isDark, Self.darkKey) } }
    var projectsDirectory: URL { didSet { save(projectsDirectory.path, Self.projectsKey) } }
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

    /// persist 为 false 时只改内存（界面冒烟用，不写用户偏好）。
    init(defaults: UserDefaults = .standard, persist: Bool = true) {
        self.defaults = defaults
        self.persist = persist
        themeID = ThemePreset.find(defaults.string(forKey: Self.themeKey))?.id ?? ThemePreset.graphite.id
        isDark = defaults.object(forKey: Self.darkKey) as? Bool ?? true
        projectsDirectory = defaults.string(forKey: Self.projectsKey).map { URL(fileURLWithPath: $0) }
            ?? Self.defaultProjectsDirectory
        modelsDirectory = defaults.string(forKey: InferenceSettings.modelsDirectoryKey)
        memoryLimitMB = defaults.object(forKey: InferenceSettings.memoryLimitKey) as? Int
        maxLanes = defaults.object(forKey: InferenceSettings.maxLanesKey) as? Int
        lastNav = defaults.string(forKey: Self.lastNavKey)
        autoScroll = defaults.object(forKey: Self.autoScrollKey) as? Bool ?? true
        launchToShelf = defaults.object(forKey: Self.launchShelfKey) as? Bool ?? false
        exportDirectory = defaults.string(forKey: Self.exportKey).map { URL(fileURLWithPath: $0, isDirectory: true) }
            ?? Self.defaultExportDirectory
    }

    static var defaultProjectsDirectory: URL {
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
        let env = ProcessInfo.processInfo.environment
        let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent("Library/Application Support")
        return ServiceConfig(
            modelsRoot: InferenceSettings.modelsRoot(environment: env, userValue: modelsDirectory, applicationSupport: support),
            memoryLimitMB: InferenceSettings.effectiveMemoryLimitMB(
                userValue: memoryLimitMB, physicalMemoryBytes: ProcessInfo.processInfo.physicalMemory),
            maxLanes: InferenceSettings.effectiveMaxLanes(userValue: maxLanes))
    }

    var renderProfile: RenderProfile { RenderProfile.make(config: serviceConfig) }

    private func save(_ value: Any?, _ key: String) {
        guard persist else { return }
        if let value { defaults.set(value, forKey: key) } else { defaults.removeObject(forKey: key) }
    }
}
