// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWInferenceProtocol
import XCTest
@testable import Audiowright

final class GenerationPaneTests: XCTestCase {
    func testHandOffRetainsDistinctFilesAndOriginalParameters() throws {
        let metadata = GenerationMetadata(modelVersion: "test@revision", parameters: #"{"seed":42}"#,
                                          audioSeconds: 1, wallSeconds: 0.5, peakMB: 123)
        let audio = GeneratedAudio(wav: Data("RIFF".utf8), metadata: metadata)
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? FileManager.default.removeItem(at: dir) }
        var files: [URL] = []
        for _ in 0..<2 {
            try audio.handOff(in: dir) { file, version, parameters in
                files.append(file)
                XCTAssertEqual(version, metadata.modelVersion)
                XCTAssertEqual(parameters, metadata.parameters)
            }
        }
        XCTAssertEqual(Set(files).count, 2)
        for file in files {
            XCTAssertEqual(file.pathExtension, "wav")
            XCTAssertEqual(try Data(contentsOf: file), audio.wav)
        }
    }
}
