// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

/// 界面冒烟能直接打开的页面（`--ui-smoke=<页面>`）。冒烟时数据都在临时目录，不写用户偏好。
enum SmokePage: String, CaseIterable {
    case shelf, shelfList = "shelf-list", empty
    case import1, import2, import3, importProgress = "import-progress"
    case importMulti = "import-multi", importCasting = "import-casting"
    case studio, studioFlat = "studio-flat", drawer, queue, settings
    case play, buffering
    /// 修复冒烟：播放跳过失败句、等待合成某句、清理缓存、磁盘错误横幅。
    case skip, pending, cache, cacheDone = "cache-done", storageError = "storage-error"
    case export, exportProgress = "export-progress", exportDone = "export-done", exportFailed = "export-failed"
    case exportLimit = "export-limit"
    /// M2 段 D：选角页签、说话人、情绪置灰、费用确认、发送确认、卡住与云端被拦横幅。
    case castingEmpty = "casting-empty", castingRunning = "casting-running", castingReview = "casting-review"
    case speakers, emotionDisabled = "emotion-disabled", costConfirm = "cost-confirm", consent
    case stalled, cloudBlocked = "cloud-blocked", spendConfirm = "spend-confirm", castingRoles = "casting-roles"
}

/// 启动参数：--ui-smoke=<页面>、--settings-tab=<分类>、--theme=<配色>、--light。
struct LaunchOptions {
    let smoke: SmokePage?
    let isLight: Bool
    let themeID: String?
    let settingsTab: String?

    init(arguments: [String] = CommandLine.arguments) {
        smoke = Self.value(of: "--ui-smoke", in: arguments).flatMap(SmokePage.init(rawValue:))
        isLight = arguments.contains("--light")
        themeID = Self.value(of: "--theme", in: arguments)
        settingsTab = Self.value(of: "--settings-tab", in: arguments)
    }

    /// 作为单元测试宿主运行时，App 只开一个空窗口。
    static var isTestHost: Bool {
        ProcessInfo.processInfo.environment["XCTestConfigurationFilePath"] != nil
    }

    private static func value(of key: String, in arguments: [String]) -> String? {
        let prefix = key + "="
        return arguments.first { $0.hasPrefix(prefix) }.map { String($0.dropFirst(prefix.count)) }
    }
}
