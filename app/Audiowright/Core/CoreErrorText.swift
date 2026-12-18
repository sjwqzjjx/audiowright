// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation

/// Rust 错误 → 界面上显示的中文。Rust 端每个变体都带了中文 message，这里只补上下文。
enum CoreErrorText {
    static func message(_ error: any Error) -> String {
        switch error {
        case ProjectError.NotFound:
            return "找不到项目（外置盘未连接？或者项目被移走了）"
        case ProjectError.PermissionDenied(let message):
            return "没有权限访问项目：\(message)"
        case let e as ProjectError:
            return projectMessage(e)
        case let e as ImportError:
            return importMessage(e)
        case let e as RendererError:
            switch e {
            case .Project(let m), .Io(let m), .Stopped(let m), .Reentrant(let m): return m
            }
        case let e as EngineError:
            return "\(e)"
        default:
            return "出错了：\(error.localizedDescription)"
        }
    }

    private static func projectMessage(_ e: ProjectError) -> String {
        switch e {
        case .NotFound(let m), .AlreadyExists(let m), .PermissionDenied(let m), .SchemaTooNew(let m),
             .Corrupt(let m), .Io(let m), .Cancelled(let m), .Invalid(let m), .Busy(let m):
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
