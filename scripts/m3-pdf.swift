// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation
import PDFKit

// 与应用一样从真实 PDF 的文字层取页，不用 TXT 代替抽取结果。
guard let document = PDFDocument(url: URL(fileURLWithPath: CommandLine.arguments[1])) else {
    exit(1)
}
let pages = (0..<document.pageCount).map { document.page(at: $0)?.string ?? "" }
FileHandle.standardOutput.write(try JSONEncoder().encode(pages))
