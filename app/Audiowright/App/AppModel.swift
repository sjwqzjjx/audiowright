// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import AWInferenceProtocol
import Foundation
import Observation

/// 整个窗口的状态：导航、弹出面板、当前项目与渲染器、引擎状态。
@Observable
@MainActor
final class AppModel {
    enum Nav: String { case shelf, studio, voices, assets, settings }

    enum Sheet: String, Identifiable {
        case importBook, export
        var id: String { rawValue }
    }

    let settings: AppSettings
    let recents: RecentProjectsStore
    let engine = EngineStatusStore()
    /// 导入向导、检查器里的声音试听。
    let voicePreview: VoicePreview

    var nav: Nav { didSet { settings.lastNav = nav.rawValue } }
    /// 队列抽屉；打开时渲染器才查队列（查询较重）。
    var showQueue = false { didSet { renderer?.queueVisible = showQueue } }
    var sheet: Sheet?
    var showSettings: Bool {
        get { nav == .settings }
        set {
            // 不在设置页时“关闭设置”不能把人带去别的页面
            guard newValue || nav == .settings else { return }
            go(newValue ? .settings : previousPage)
        }
    }
    private var previousPage: Nav = .shelf
    /// 声音库页面的状态。跟着 App 走，离开页面不丢没保存的草稿。
    @ObservationIgnored private(set) lazy var voiceStudio = VoiceStudio(self)
    var mixSession: MixSession?
    /// 换书前等用户决定怎么处理未应用的混音修改。
    var mixExit: MixExit?
    var editingMix: Bool { mixSession != nil }
    var voiceLibraryVersion = 0
    /// 更改项目目录时正在搬移声音库。
    var movingVoices = false
    /// 上次更改项目目录的问题或提醒。
    var projectsNotice: String?
    var pendingVoiceSwitch: PendingVoiceSwitch? { didSet { holdSwitchedCloudLines() } }
    /// 用户已点应用、切换还没做完：确认框关了也继续扣住受影响的云端句。
    @ObservationIgnored var committingSwitch = false
    var lastVoiceSwitch: VoiceUndo?
    var switchingVoice = false
    var voiceFailure: String?
    var settingsTab: SettingsTab = .general
    var railExpanded = true
    var showInspector = true
    var inspectorTab: InspectorTab = .settings
    var shelfLayout: ShelfLayout = .grid
    var shelfQuery = ""

    var project: ProjectStore?
    var renderer: RenderController?
    /// 当前项目的章节播放器（打开项目时建，关闭时放掉）。
    var player: ChapterPlayer?
    @ObservationIgnored let nowPlaying = NowPlayingBridge()
    var importStore: ImportStore?
    /// 当前书的选角任务。
    var casting: CastingStore?
    /// 本次引擎的地址快照。设置里的新地址只影响下一次启动或续跑。
    @ObservationIgnored var activeCastingEndpoint: CastingEndpoint?
    /// 按章试听（试听计划）。
    let preview = PreviewPlayer()
    /// 弹窗关闭或换书时，连同尚未确认的发送范围一起作废。
    var castingConsent: CastingConsent?
    var castingConsentHost: String? {
        didSet { if castingConsentHost == nil { castingConsent = nil } }
    }
    /// 云端句开始合成前的费用确认（生成有声书、导出范围、横幅“查看费用”）。
    var costConfirm: CloudCostEstimate?
    /// 确认费用之后做什么。
    @ObservationIgnored var costConfirmAction: CostConfirmAction = .generateBook
    /// 多人演播导入：远程选角时可预热本机旁白，应用后整书合成；放弃选角时回到暂停。
    var awaitingCastingApply = false
    /// 导出面板的状态（面板打开时有值）。
    var exporter: ExportController?
    /// 设置 → 存放位置 → 清理缓存（针对当前打开的项目）。
    @ObservationIgnored let cacheCleanup = CacheCleanup()
    var currentRecentID: UUID?
    var isOpening = false
    /// 窗口顶部的中文提示横幅（打开失败、渲染出错等），不弹系统 alert。
    var banner: String?

    /// 推理服务客户端；界面冒烟时为 nil（用假引擎）。
    @ObservationIgnored let client: InferenceClient?
    /// 客户端在任意线程读的推理配置快照（设置改了之后更新）。
    @ObservationIgnored let configBox: ServiceConfigBox
    @ObservationIgnored let makeEngine: @Sendable () -> any TtsEngine
    /// 凭据（钥匙串；冒烟和测试用内存版）。
    @ObservationIgnored let credentials: any CredentialStore
    /// 按设置里的 OpenAI 兼容接口造选角引擎；测试和冒烟注入假引擎。
    @ObservationIgnored let makeCastingEngine: @MainActor (CastingEndpoint) throws -> any LlmEngine

    init(settings: AppSettings, recents: RecentProjectsStore, client: InferenceClient?, configBox: ServiceConfigBox,
         credentials: any CredentialStore = MemoryCredentialStore(),
         makeCastingEngine: (@MainActor (CastingEndpoint) throws -> any LlmEngine)? = nil,
         makeEngine: @escaping @Sendable () -> any TtsEngine) {
        self.credentials = credentials
        self.makeCastingEngine = makeCastingEngine ?? { endpoint in
            try CastingEngineFactory.make(endpoint, secrets: credentials)
        }
        self.settings = settings
        self.configBox = configBox
        self.recents = recents
        self.client = client
        self.makeEngine = makeEngine
        if let client {
            voicePreview = VoicePreview { XpcTtsEngine(client: client, foreground: true) }
        } else {
            voicePreview = VoicePreview(makeEngine: makeEngine)
        }
        // 判断选角接口是否在本机要用本机名；完整名单会查 DNS，放到后台先取好
        LocalMachineNames.prefetch()
        // 首次启动打开书架；之后回到上次的页面（书不会自动打开，所以制作页改回书架）
        let initial: Nav = settings.launchToShelf ? .shelf : (settings.lastNav.flatMap(Nav.init(rawValue:)) ?? .shelf)
        nav = initial == .studio ? .shelf : initial
        voicePreview.blockedReason = { [weak self] in
            self?.renderer?.isHeldForCasting == true ? "选角进行中，合成已暂停，暂时不能试听" : nil
        }
    }

    /// 正式运行：连真实推理服务。
    static func live(settings: AppSettings) -> AppModel {
        let box = ServiceConfigBox(settings.serviceConfig)
        let client = InferenceClient(config: { box.value })
        return AppModel(settings: settings, recents: RecentProjectsStore(fileURL: RecentProjectsStore.defaultFileURL),
                        client: client, configBox: box, credentials: KeychainSecretStore(),
                        makeEngine: { XpcTtsEngine(client: client) })
    }

    /// 制作页顶部横幅：项目操作（改字、分页、换声音…）和渲染器（入队、换一版、启动…）的错误。
    var studioMessage: String? { project?.banner ?? renderer?.lastError ?? player?.error ?? casting?.error }

    func dismissStudioMessage() {
        casting?.error = nil
        project?.banner = nil
        renderer?.lastError = nil
        player?.error = nil
    }

    var palette: Palette { settings.palette }
    var hasProject: Bool { project != nil }

    func refreshEngine() async {
        guard let client else { return }
        await engine.refresh(client: client)
    }

    func openSettings(_ tab: SettingsTab? = nil) {
        if let tab { settingsTab = tab }
        showSettings = true
    }

    func go(_ nav: Nav) {
        guard nav == .voices || !blockedByRecording() else { return }
        showQueue = false
        if nav == .settings, self.nav != .settings { previousPage = self.nav }
        self.nav = nav
    }
}

/// 推理配置的线程安全快照：InferenceClient 在后台线程读取。
final class ServiceConfigBox: @unchecked Sendable {
    private let lock = NSLock()
    private var current: ServiceConfig

    init(_ value: ServiceConfig) { current = value }

    var value: ServiceConfig {
        get { lock.withLock { current } }
        set { lock.withLock { current = newValue } }
    }
}
