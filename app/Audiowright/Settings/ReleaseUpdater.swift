// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI
#if canImport(Sparkle)
import Sparkle
#endif

/// 自动更新。App 启动时调用 start()，之后 Sparkle 按用户的开关和间隔自行检查。
@MainActor
enum ReleaseUpdater {
    static var configured: Bool {
        ReleaseUpdateConfig.valid(feed: Bundle.main.infoDictionary?["SUFeedURL"] as? String,
                                  key: Bundle.main.infoDictionary?["SUPublicEDKey"] as? String)
    }

    #if canImport(Sparkle)
    // 没有可信更新源时不创建，避免 Sparkle 启动后报配置错误。
    private static let controller = configured
        ? SPUStandardUpdaterController(startingUpdater: true, updaterDelegate: nil, userDriverDelegate: nil) : nil

    static func start() { _ = controller }
    static func check() { controller?.checkForUpdates(nil) }
    /// 开关存在 Sparkle 自己的偏好里，启动时即按它执行；首次由 Sparkle 询问用户。
    static var automatic: Bool {
        get { controller?.updater.automaticallyChecksForUpdates ?? false }
        set { controller?.updater.automaticallyChecksForUpdates = newValue }
    }
    static let included = true
    #else
    static func start() {}
    static func check() {}
    static var automatic: Bool { get { false } set { _ = newValue } }
    static let included = false
    #endif
}

struct ReleaseUpdateButton: View {
    @State private var automatic = ReleaseUpdater.automatic

    var body: some View {
        if !ReleaseUpdater.included {
            Text("此构建未包含 Sparkle，无法自动更新。")
        } else if !ReleaseUpdater.configured {
            Text("此版本未配置可信更新源。")
        } else {
            SettingsRow(title: "自动检查更新", detail: "启动时和之后定期访问更新源，不会自动安装。") {
                Toggle("", isOn: $automatic).labelsHidden().toggleStyle(AWSwitchStyle())
                    .onChange(of: automatic) { ReleaseUpdater.automatic = automatic }
            }
            Button("检查更新") { ReleaseUpdater.check() }
        }
    }
}
