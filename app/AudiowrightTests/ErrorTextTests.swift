// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import AWInferenceProtocol
import XCTest
@testable import Audiowright

/// 界面上的错误文案：一律中文，不出现内部类型名、枚举值，也不重复前缀。
final class ErrorTextTests: XCTestCase {
    private let internalNames = ["EngineError", "InferenceError", "Unavailable", "Failed(", "serviceUnavailable",
                                 "synthesisFailed", "modelNotFound", "message:"]

    private func assertClean(_ text: String, file: StaticString = #filePath, line: UInt = #line) {
        for name in internalNames {
            XCTAssertFalse(text.contains(name), "文案里有内部名称 \(name)：\(text)", file: file, line: line)
        }
    }

    func testEngineErrorsAreChinese() {
        let unavailable = CoreErrorText.message(EngineError.Unavailable(message: "推理服务连接失败：x"))
        XCTAssertEqual(unavailable, "本机引擎不可用：推理服务连接失败：x")
        XCTAssertEqual(CoreErrorText.message(EngineError.Failed(message: "爆了")), "合成失败：爆了")
        XCTAssertEqual(CoreErrorText.message(EngineError.Cancelled), "已取消")
        assertClean(unavailable)
    }

    func testInferenceErrorsUseTheirChineseMessage() {
        let text = CoreErrorText.message(InferenceError(.serviceUnavailable, "推理服务连接失败：没有启动"))
        XCTAssertEqual(text, "推理服务连接失败：没有启动")
        assertClean(text)
    }

    func testXpcEngineMessagesHaveNoKindNames() {
        for kind in [InferenceError.Kind.serviceUnavailable, .modelNotFound, .synthesisFailed, .unsupportedLanguage,
                     .timedOut] {
            let error = XpcTtsEngine.engineError(from: InferenceError(kind, "找不到模型文件"))
            switch error {
            case .Unavailable(let m), .Failed(let m), .TimedOut(let m):
                XCTAssertEqual(m, "找不到模型文件")
            case .Cancelled:
                XCTFail("不该是取消")
            }
            assertClean(CoreErrorText.message(error))
        }
        // 服务没给原因时按种类给中文短语
        guard case .Unavailable(let m) = XpcTtsEngine.engineError(from: InferenceError(.modelNotFound, "")) else {
            return XCTFail("应为 Unavailable")
        }
        XCTAssertFalse(m.isEmpty)
        assertClean(m)
    }

    func testPermissionDeniedIsNotRepeated() {
        let text = CoreErrorText.message(ProjectError.PermissionDenied(message: "没有权限访问这个位置，请在系统设置里允许"))
        XCTAssertEqual(text, "没有权限访问这个位置，请在系统设置里允许")
    }

    /// Rust 事件里的失败原因自带前缀（“合成失败：…”“写缓存失败：…”“不支持的语言：…”），界面原样显示。
    func testFailureReasonShownVerbatim() {
        XCTAssertEqual(CoreErrorText.failureReason("合成失败：测试失败"), "合成失败：测试失败")
        XCTAssertEqual(CoreErrorText.failureReason("写缓存失败：磁盘满"), "写缓存失败：磁盘满")
        XCTAssertEqual(CoreErrorText.failureReason("不支持的语言：fr"), "不支持的语言：fr")
        XCTAssertEqual(CoreErrorText.failureReason(nil), "合成失败（原因未知）")
    }

    func testEngineUnavailableStatusLine() {
        XCTAssertEqual(CoreErrorText.engineUnavailable("推理服务连接失败：x"), "本机引擎不可用：推理服务连接失败：x")
        XCTAssertEqual(CoreErrorText.engineUnavailable("渲染暂停：数据库忙"), "渲染暂停：数据库忙")
    }

    /// 云端暂停是单独的事件（CoreEvent.cloudPaused，带原因类别），文字按类别组织，不解析核心文案。
    func testCloudPauseTextByReason() {
        XCTAssertEqual(CoreErrorText.cloudPause(reason: .unavailable, detail: "凭据无效", limitedRequests: 0),
                       "云端已暂停（凭据无效）：本机句子照常合成，处理好后点“继续”")
        let limited = CoreErrorText.cloudPause(reason: .rateLimited, detail: "火山引擎限流（并发超限）",
                                               limitedRequests: 9)
        XCTAssertTrue(limited.hasPrefix("云端已暂停（持续限流，9 次请求被拒"), limited)
        XCTAssertTrue(limited.contains("调低火山引擎并发"), limited)
        XCTAssertFalse(limited.contains("本机引擎不可用"))
    }

    func testTimedOutEngineErrorIsShownAsIs() {
        XCTAssertEqual(CoreErrorText.message(EngineError.TimedOut(message: "合成超时，工作进程已回收")),
                       "合成超时，工作进程已回收")
    }

    /// 跨段 I-2：系统错误（POSIX、Cocoa 文件错误）转中文，不出现 “os error” 和英文系统信息。
    func testSystemErrorsAreChinese() {
        let full = CoreErrorText.message(NSError(domain: NSPOSIXErrorDomain, code: Int(ENOSPC)))
        XCTAssertTrue(full.contains("磁盘空间不足"), full)
        let gone = CoreErrorText.message(NSError(domain: NSPOSIXErrorDomain, code: Int(EIO)))
        XCTAssertTrue(gone.contains("存放位置不可用"), gone)
        let cocoaFull = CoreErrorText.message(CocoaError(.fileWriteOutOfSpace))
        XCTAssertTrue(cocoaFull.contains("磁盘空间不足"), cocoaFull)
        let readOnly = CoreErrorText.message(CocoaError(.fileWriteVolumeReadOnly))
        XCTAssertTrue(readOnly.contains("存放位置不可用"), readOnly)
        let other = CoreErrorText.message(NSError(domain: NSPOSIXErrorDomain, code: Int(EMFILE)))
        XCTAssertFalse(other.contains("os error"), other)
        XCTAssertFalse(other.contains("Domain"), other)
    }

    func testStorageStateTextIsShownAsIs() {
        let text = RenderText.state(.storageUnavailable("存放位置不可用（外置盘已断开？）：请确认"))
        XCTAssertEqual(text, "存放位置不可用（外置盘已断开？）：请确认")
    }
}
