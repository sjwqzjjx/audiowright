// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

/// 推理服务的错误。可编码，以便经 XPC 传递。
public struct InferenceError: Error, Codable, Sendable, Equatable {
    public enum Kind: String, Codable, Sendable {
        case invalidRequest, unsupportedVoice, unsupportedLanguage,
             modelNotFound, modelLoadFailed, synthesisFailed, workerCrashed,
             cancelled, serviceUnavailable,
             /// 合成超时：工作进程已回收并重试过一次。调用方不应再重试。
             timedOut
    }

    public var kind: Kind
    public var message: String

    public init(kind: Kind, message: String) {
        self.kind = kind
        self.message = message
    }

    public init(_ kind: Kind, _ message: String) {
        self.init(kind: kind, message: message)
    }
}
