// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import AWInferenceProtocol
import Foundation

/// 错误 → 界面上显示的中文（全 App 唯一入口）。Rust 端每个变体都带了中文 message，这里只补必要的上下文，
/// 不输出内部类型名、枚举值。
enum CoreErrorText {
    static func message(_ error: any Error) -> String {
        switch error {
        case ProjectError.NotFound:
            return "找不到项目（外置盘未连接？或者项目被移走了）"
        case let e as ProjectError:
            return projectMessage(e)
        case let e as ImportError:
            return importMessage(e)
        case let e as RendererError:
            switch e {
            case .Project(let m), .Io(let m), .Stopped(let m), .Reentrant(let m): return m
            }
        case let e as EngineError:
            switch e {
            case .Unavailable(let m): return "本机引擎不可用：\(m)"
            case .Failed(let m): return "合成失败：\(m)"
            case .Cancelled: return "已取消"
            }
        case let e as ExportError:
            return exportMessage(e)
        case let e as AudioError:
            switch e {
            case .Project(let m), .Audio(let m, _), .Invalid(let m): return m
            }
        case let e as InferenceError:
            return e.message.isEmpty ? XpcTtsEngine.phrase(e.kind) : e.message
        default:
            return "出错了：\(error.localizedDescription)"
        }
    }

    /// 句子的失败原因。渲染事件里的原因自带前缀（“合成失败：…”“写缓存失败：…”“不支持的语言：…”），原样显示。
    static func failureReason(_ reason: String?) -> String {
        guard let reason, !reason.isEmpty else { return "合成失败（原因未知）" }
        return reason
    }

    /// 渲染器 EngineUnavailable 事件的状态说明。数据库出错导致的暂停自带“渲染暂停：”，不再加前缀。
    static func engineUnavailable(_ message: String) -> String {
        message.hasPrefix("渲染暂停") ? message : "本机引擎不可用：\(message)"
    }

    private static func projectMessage(_ e: ProjectError) -> String {
        switch e {
        case .NotFound(let m), .AlreadyExists(let m), .PermissionDenied(let m), .SchemaTooNew(let m),
             .Corrupt(let m), .Io(let m), .Cancelled(let m), .Invalid(let m), .Busy(let m):
            return m
        }
    }

    private static func exportMessage(_ e: ExportError) -> String {
        switch e {
        case .NotReady(let m, _, _), .TooManyChapters(let m), .Nothing(let m), .TooLarge(let m), .Encoder(let m),
             .Audio(let m, _), .Io(let m), .Cancelled(let m), .Invalid(let m), .Project(let m):
            return m
        }
    }

    private static func importMessage(_ e: ImportError) -> String {
        switch e {
        case .UnsupportedFormat(let m), .Corrupt(let m), .Protected(let m), .Encoding(let m), .Io(let m),
             .Cancelled(let m), .InvalidEdit(let m):
            return m
        }
    }
}
