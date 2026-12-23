// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import CryptoKit
import Foundation

// 仅核对本地 appcast 和最终归档。验签只读取 App 声明的公开资料。
func fail(_ message: String) -> Never {
    FileHandle.standardError.write(Data((message + "\n").utf8))
    exit(1)
}

func https(_ value: String?) -> URL? {
    guard let value, let url = URL(string: value), url.scheme == "https",
          url.host?.isEmpty == false, url.user == nil, url.password == nil else { return nil }
    return url
}

let args = CommandLine.arguments
guard args.count == 4 else {
    fail("用法：swift scripts/m7-check-update.swift Audiowright.app appcast.xml 最终归档")
}
let plist = URL(fileURLWithPath: args[1]).appendingPathComponent("Contents/Info.plist")
let info = try PropertyListSerialization.propertyList(from: Data(contentsOf: plist), format: nil)
guard let dict = info as? [String: Any], https(dict["SUFeedURL"] as? String) != nil,
      let version = dict["CFBundleVersion"] as? String, !version.isEmpty,
      let short = dict["CFBundleShortVersionString"] as? String, !short.isEmpty,
      let key = dict["SUPublicEDKey"] as? String, let bytes = Data(base64Encoded: key),
      let verifier = try? Curve25519.Signing.PublicKey(rawRepresentation: bytes)
else { fail("缺少可信更新源、公钥或应用版本。") }

let xml = try Data(contentsOf: URL(fileURLWithPath: args[2]))
guard xml.count <= 4_000_000, let text = String(data: xml, encoding: .utf8),
      !text.contains("<!DOCTYPE") else { fail("更新清单过大、编码错误或包含外部声明。") }
let feed = try XMLDocument(data: xml, options: [.nodeLoadExternalEntitiesNever])
let archive = URL(fileURLWithPath: args[3])
let payload = try Data(contentsOf: archive, options: .alwaysMapped)
let entries = try feed.nodes(forXPath: "/rss/channel/item").compactMap { $0 as? XMLElement }
let matches = entries.filter { $0.elements(forName: "sparkle:version").first?.stringValue == version }
guard matches.count == 1, let item = matches.first,
      item.elements(forName: "sparkle:shortVersionString").first?.stringValue == short,
      let file = item.elements(forName: "enclosure").first,
      let url = https(file.attribute(forName: "url")?.stringValue), url.lastPathComponent == archive.lastPathComponent,
      file.attribute(forName: "length")?.stringValue == String(payload.count), !payload.isEmpty,
      let encoded = file.attribute(forName: "sparkle:edSignature")?.stringValue,
      let signature = Data(base64Encoded: encoded), verifier.isValidSignature(signature, for: payload)
else { fail("更新版本、归档地址、字节数或 Ed25519 签名不匹配。") }
print("本地更新清单与归档验签通过。")
