// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import XCTest
@testable import Audiowright

final class ReleaseManifestTests: XCTestCase {
    func testBundledManifestsCoverSpeechAndReferenceTools() throws {
        let choices = ReleaseModelChoice.all
        XCTAssertEqual(Set(choices.map(\.rawValue)).count, 8)
        XCTAssertEqual(Set(choices.map(\.huggingFaceRepo)).count, 8)
        for choice in choices {
            let url = try XCTUnwrap(Bundle.main.url(forResource: choice.rawValue, withExtension: "json"),
                                    choice.rawValue)
            let plan = try JSONDecoder().decode(ReleaseDownload.self, from: Data(contentsOf: url))
            try plan.validate(repository: choice.huggingFaceRepo)
            let files = Set(plan.files.map(\.path))
            XCTAssertTrue(files.contains(plan.configPath))
            if choice.tts != nil {
                XCTAssertTrue(files.isSuperset(of: ["speech_tokenizer/config.json",
                    "speech_tokenizer/model.safetensors", "vocab.json", "merges.txt"]))
            }
            XCTAssertGreaterThan(plan.total, 1_000_000)
        }
    }
}
