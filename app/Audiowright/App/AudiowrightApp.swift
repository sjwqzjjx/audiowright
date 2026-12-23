// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AppKit
import SwiftUI

/// 退出前停掉渲染器（在飞的句子改回待合成，下次接着做）。
@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate {
    var model: AppModel?

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard let model, model.renderer != nil else { return .terminateNow }
        Task { @MainActor in
            await model.closeProject()
            sender.reply(toApplicationShouldTerminate: true)
        }
        return .terminateLater
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }
}

@main
struct AudiowrightApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var delegate
    @State private var model: AppModel
    private let launch = LaunchOptions()

    init() {
        let launch = LaunchOptions()
        _model = State(initialValue: AppBootstrap.makeModel(launch: launch))
    }

    var body: some Scene {
        WindowGroup("声剧坊 Audiowright") {
            Group {
                if LaunchOptions.isTestHost {
                    Text("声剧坊（测试宿主）").padding(40)
                } else {
                    RootView()
                        .frame(minWidth: 1100, minHeight: 700)
                        .task { await AppBootstrap.start(model, launch: launch, delegate: delegate) }
                }
            }
            .environment(model)
            .environment(\.palette, model.palette)
            .preferredColorScheme(model.settings.isDark ? .dark : .light)
        }
        .windowStyle(.hiddenTitleBar)
        .defaultSize(width: 1440, height: 900)
        .commands { AppCommands(model: model) }
    }
}

/// 启动：正式运行连真实服务；界面冒烟和测试宿主用临时目录、不写用户偏好。
@MainActor
enum AppBootstrap {
    static func makeModel(launch: LaunchOptions) -> AppModel {
        guard launch.smoke != nil || LaunchOptions.isTestHost else {
            return AppModel.live(settings: AppSettings())
        }
        let settings = AppSettings(defaults: UserDefaults(suiteName: "org.audiowright.smoke") ?? .standard, persist: false)
        settings.themeID = ThemePreset.find(launch.themeID)?.id ?? ThemePreset.graphite.id
        settings.isDark = !launch.isLight
        settings.lastNav = nil
        let dir = SmokeFixture.directory
        settings.projectsDirectory = dir.appendingPathComponent("projects")
        let recents = RecentProjectsStore(fileURL: dir.appendingPathComponent("recent-projects.json"))
        return AppModel(settings: settings, recents: recents, client: nil,
                        configBox: ServiceConfigBox(settings.serviceConfig), credentials: MemoryCredentialStore(),
                        makeCastingEngine: { _ in SmokeFixture.castingEngine() }, makeEngine: { SmokeEngine() })
    }

    private static let spaceKey = SpaceKeyMonitor()

    static func start(_ model: AppModel, launch: LaunchOptions, delegate: AppDelegate) async {
        delegate.model = model
        spaceKey.install { [weak model] in
            guard let model, model.acceptsSpaceForPlayback else { return false }
            Task { await model.togglePlayback() }
            return true
        }
        if let page = launch.smoke {
            await SmokeFixture.apply(page, to: model, launch: launch)
        } else {
            ReleaseUpdater.start()
            Task.detached(priority: .utility) { VoiceCapture.cleanStaleRecordings() }
            await model.refreshEngine()
        }
    }
}
