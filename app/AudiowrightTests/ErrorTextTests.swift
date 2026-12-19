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
        for kind in [InferenceError.Kind.serviceUnavailable, .modelNotFound, .synthesisFailed, .unsupportedLanguage] {
            let error = XpcTtsEngine.engineError(from: InferenceError(kind, "找不到模型文件"))
            switch error {
            case .Unavailable(let m), .Failed(let m):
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
}
