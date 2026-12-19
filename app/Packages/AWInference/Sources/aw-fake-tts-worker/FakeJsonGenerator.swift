// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import AWInference
import AWWorkerProtocol

/// 假 JSON 生成器：返回 {"echo":<user 的字节数>}；user 含 crashOn 时 abort()，含 FAIL 抛错。
struct FakeJsonGenerator: JsonGenerator {
    struct Failure: Error, CustomStringConvertible {
        var description: String { "假生成器按要求失败" }
    }

    var perCallDelay: Duration = .milliseconds(1)
    var crashOn: String?

    func generate(_ job: LlmJob) async throws -> LlmGeneration {
        if let crashOn, !crashOn.isEmpty, job.user.contains(crashOn) { abort() }
        if job.user.contains("FAIL") { throw Failure() }
        try await Task.sleep(for: perCallDelay)
        return LlmGeneration(text: #"{"echo":\#(job.user.utf8.count)}"#, promptTokens: 7, outputTokens: 3)
    }
}
