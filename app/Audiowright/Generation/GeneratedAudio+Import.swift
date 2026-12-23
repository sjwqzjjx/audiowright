// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWInferenceProtocol
import Foundation

extension GeneratedAudio {
    /// 试听只保留内存数据。采纳时交接独立文件，允许素材库在回调返回后异步归档。
    func handOff(in directory: URL = FileManager.default.temporaryDirectory.appendingPathComponent("Audiowright-Generated"),
                 onGenerated: (URL, String, String) -> Void) throws {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true,
                                                attributes: [.posixPermissions: 0o700])
        let target = directory.appendingPathComponent(UUID().uuidString).appendingPathExtension("wav")
        try wav.write(to: target, options: .withoutOverwriting)
        onGenerated(target, metadata.modelVersion, metadata.parameters)
    }
}
