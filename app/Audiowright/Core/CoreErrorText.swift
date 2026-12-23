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
            case .TimedOut(let m): return m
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
            return systemMessage(error as NSError)
        }
    }

    static let storageFull = "磁盘空间不足：存放位置所在的磁盘已满，请腾出空间后点“重试”"
    static let storageUnavailable = "存放位置不可用（外置盘已断开？）：请确认磁盘已连接并且可以写入，然后点“重试”"

    /// 系统错误（POSIX、Cocoa 文件错误）转中文；不认识的只给错误码，不带英文系统信息。
    static func systemMessage(_ e: NSError) -> String {
        if e.domain == NSPOSIXErrorDomain { return posixMessage(Int32(e.code)) }
        if e.domain == NSCocoaErrorDomain {
            if let underlying = e.userInfo[NSUnderlyingErrorKey] as? NSError, underlying.domain == NSPOSIXErrorDomain {
                return posixMessage(Int32(underlying.code))
            }
            switch e.code {
            case NSFileWriteOutOfSpaceError: return storageFull
            case NSFileWriteVolumeReadOnlyError: return storageUnavailable
            case NSFileNoSuchFileError, NSFileReadNoSuchFileError: return "找不到文件（外置盘未连接？或者文件被移走了）"
            case NSFileWriteNoPermissionError, NSFileReadNoPermissionError: return "没有权限读写这个位置"
            case NSFileWriteFileExistsError: return "文件已经存在"
            default: return "文件读写失败（错误码 \(e.code)）"
            }
        }
        if e.domain == NSOSStatusErrorDomain || e.domain == "com.apple.coreaudio.avfaudio" {
            return "音频设备出错（错误码 \(e.code)），请检查输出设备后重试"
        }
        return "出错了（\(e.domain) 错误码 \(e.code)）"
    }

    private static func posixMessage(_ code: Int32) -> String {
        switch code {
        case ENOSPC, EDQUOT: storageFull
        case EIO, ENXIO, ENODEV, EROFS, ESTALE: storageUnavailable
        case ENOENT: "找不到文件（外置盘未连接？或者文件被移走了）"
        case EACCES, EPERM: "没有权限读写这个位置"
        case EMFILE, ENFILE: "同时打开的文件太多，请关闭一些程序后重试"
        case ETIMEDOUT: "操作超时，请重试"
        default: "系统错误（错误码 \(code)）"
        }
    }

    /// 句子的失败原因。渲染事件里的原因自带前缀（“合成失败：…”“写缓存失败：…”“不支持的语言：…”），原样显示。
    static func failureReason(_ reason: String?) -> String {
        guard let reason, !reason.isEmpty else { return "合成失败（原因未知）" }
        return reason
    }

    /// 渲染器 EngineUnavailable 事件（本机引擎或数据库）的状态说明。数据库出错导致的暂停自带“渲染暂停：”，
    /// 不再加前缀。云端暂停走单独的 `CloudPaused` 事件（见 `cloudPause`）。
    static func engineUnavailable(_ message: String) -> String {
        message.hasPrefix("渲染暂停") ? message : "本机引擎不可用：\(message)"
    }

    /// 云端暂停（`CoreEvent.cloudPaused`）的界面文字：“云端已暂停（原因）：本机句子照常合成，…”。
    static func cloudPause(reason: CloudPauseReason, detail: String, limitedRequests: UInt32) -> String {
        switch reason {
        case .unavailable:
            return "云端已暂停（\(detail)）：本机句子照常合成，处理好后点“继续”"
        case .rateLimited:
            return "云端已暂停（持续限流，\(limitedRequests) 次请求被拒：\(detail)）：本机句子照常合成，"
                + "稍等几分钟后点“继续”，或在设置里调低火山引擎并发"
        }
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
        case .NotReady(let m, _, _), .MixIssues(let m, _), .TooManyChapters(let m), .Nothing(let m), .TooLarge(let m), .Encoder(let m),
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
