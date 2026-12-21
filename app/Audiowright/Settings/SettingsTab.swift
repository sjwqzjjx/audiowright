// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

/// 设置面板的分类。
enum SettingsTab: String, CaseIterable, Identifiable {
    case general, appearance, models, casting, storage, cloud, about
    var id: String { rawValue }

    var title: String {
        switch self {
        case .general: "通用"
        case .appearance: "外观"
        case .models: "模型"
        case .casting: "选角"
        case .storage: "存放位置"
        case .cloud: "云端引擎"
        case .about: "关于"
        }
    }

    var symbol: String {
        switch self {
        case .general: "gearshape"
        case .appearance: "paintpalette"
        case .models: "cpu"
        case .casting: "person.2"
        case .storage: "externaldrive"
        case .cloud: "cloud"
        case .about: "info.circle"
        }
    }
}
