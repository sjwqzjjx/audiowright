// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

extension LlmEngine {
    /// 没有另外说明的引擎一次只发一个请求。
    public func parallel() -> UInt32 { 1 }
}
