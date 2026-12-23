// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import CryptoKit
import Foundation

enum ReleaseUpdateConfig {
    static func valid(feed: String?, key: String?) -> Bool {
        guard let feed, let url = URL(string: feed), url.scheme == "https", url.host?.isEmpty == false,
              url.user == nil, url.password == nil, let key, Data(base64Encoded: key)?.count == 32
        else { return false }
        return true
    }
}

/// 清单来自安装包或用户明确选择的本地文件。镜像只提供内容，不能改动目标快照和校验值。
struct ReleaseDownload: Codable, Sendable {
    struct File: Codable, Sendable {
        let path: String
        let size: Int64
        let sha256: String
    }

    struct Failure: LocalizedError {
        let errorDescription: String?
        init(_ message: String) { errorDescription = message }
    }

    struct Chunk: Sendable {
        let status: Int
        let range: String?
        let data: Data
    }

    /// 服务器明确拒绝。408、429 和 5xx 会重试，其余直接报错。
    struct Rejected: Error { let status: Int }

    enum Outcome: Sendable { case downloaded, alreadyInstalled }

    static let maxRetries = 5

    let repository: String
    let revision: String
    let files: [File]

    var configPath: String {
        repository == "mlx-community/DeepFilterNet-mlx" ? "v3/config.json" : "config.json"
    }

    var total: Int64 { files.reduce(0) { $0 + $1.size } }

    func validate(repository expected: String) throws {
        func safe(_ path: String) -> Bool {
            path.split(separator: "/", omittingEmptySubsequences: false).allSatisfy { part in
                !part.isEmpty && part.count < 256 && !part.hasPrefix(".") &&
                    part.allSatisfy { $0.isASCII && ($0.isLetter || $0.isNumber || "-_.".contains($0)) }
            }
        }
        func hex(_ value: String, _ length: Int) -> Bool {
            value.count == length && value.allSatisfy { $0.isHexDigit && !$0.isUppercase && $0.isASCII }
        }
        guard repository == expected, safe(repository), repository.split(separator: "/").count == 2,
              hex(revision, 40), (1...4096).contains(files.count),
              Set(files.map { $0.path.lowercased() }).count == files.count,
              files.contains(where: { $0.path == configPath }),
              files.contains(where: { $0.path.hasSuffix(".safetensors") }),
              files.allSatisfy({ safe($0.path) && (1...100_000_000_000).contains($0.size) && hex($0.sha256, 64) })
        else { throw Failure("下载清单与选定模型不匹配，或缺少快照、权重、大小或校验值。") }
    }

    private static func verify(_ url: URL, file: File) throws -> Bool {
        let handle = try FileHandle(forReadingFrom: url)
        defer { try? handle.close() }
        guard try handle.seekToEnd() == file.size else { return false }
        try handle.seek(toOffset: 0)
        var hash = SHA256()
        while let data = try handle.read(upToCount: 1 << 20), !data.isEmpty {
            try Task.checkCancellation()
            hash.update(data: data)
        }
        return hash.finalize().map { String(format: "%02x", $0) }.joined() == file.sha256
    }

    private static let session: URLSession = {
        let config = URLSessionConfiguration.ephemeral
        config.urlCredentialStorage = nil
        config.httpCookieStorage = nil
        config.urlCache = nil
        return URLSession(configuration: config)
    }()

    private static func request(_ request: URLRequest) async throws -> Chunk {
        let (url, response) = try await session.download(for: request)
        defer { try? FileManager.default.removeItem(at: url) }
        guard let http = response as? HTTPURLResponse, http.url?.scheme == "https",
              (200...599).contains(http.statusCode) else { throw Failure("下载服务器未返回有效文件，请检查地址和模型版本。") }
        guard [200, 206].contains(http.statusCode) else { throw Rejected(status: http.statusCode) }
        return Chunk(status: http.statusCode, range: http.value(forHTTPHeaderField: "Content-Range"),
                     data: try Data(contentsOf: url, options: .alwaysMapped))
    }

    private static func transient(_ error: any Error) -> Bool {
        if let rejected = error as? Rejected { return [408, 429].contains(rejected.status) || rejected.status >= 500 }
        return [.timedOut, .networkConnectionLost, .notConnectedToInternet, .cannotConnectToHost, .cannotFindHost,
                .dnsLookupFailed, .badServerResponse, .secureConnectionFailed].contains((error as? URLError)?.code)
    }

    /// 网络抖动自动重试，间隔逐次加倍。进度按块保存，重试不会重下已完成的部分。
    private static func fetchWithRetry(_ request: URLRequest, retrying: @Sendable (Int) -> Void,
                                       pause: @Sendable (Int) async throws -> Void,
                                       fetch: @Sendable (URLRequest) async throws -> Chunk) async throws -> Chunk {
        var attempt = 0
        while true {
            try Task.checkCancellation()
            do {
                return try await fetch(request)
            } catch where transient(error) && attempt < maxRetries {
                attempt += 1
                retrying(attempt)
                try await pause(attempt)
            } catch let rejected as Rejected {
                throw Failure("下载服务器拒绝了请求（HTTP \(rejected.status)），请检查地址和模型版本。已下载的部分会保留。")
            } catch where transient(error) {
                throw Failure("网络连接多次中断，已自动重试 \(maxRetries) 次。已下载的部分会保留，可稍后继续。")
            }
        }
    }

    /// 在根目录和其下的 hub 里找同一修订。
    private func snapshot(_ root: URL) -> URL? {
        ReleaseStorage.snapshot(root: root, repository: repository, revision: revision)
    }

    /// 还要下载的部分：没有快照时是全部，有快照时只含缺少的文件；nil 表示一个不缺。只看有没有，不校验内容。
    func remaining(root: URL) -> ReleaseDownload? {
        guard let snapshot = snapshot(root) else { return self }
        // 会跟随 HF 缓存的符号链接；链接还在、内容没了的也算缺。
        let absent = files.filter { !FileManager.default.fileExists(atPath: snapshot.appendingPathComponent($0.path).path) }
        return absent.isEmpty ? nil : ReleaseDownload(repository: repository, revision: revision, files: absent)
    }

    /// 逐个校验快照里已有的文件，只读，不改动。
    private func verifyPresent(in snapshot: URL, except absent: Set<String>,
                               progress: @Sendable (Int64, Int64) -> Void) throws {
        let present = files.filter { !absent.contains($0.path) }
        let bytes = present.reduce(0) { $0 + $1.size }
        var done: Int64 = 0
        for file in present {
            try Task.checkCancellation()
            guard try Self.verify(snapshot.appendingPathComponent(file.path).resolvingSymlinksInPath(), file: file)
            else { throw Failure("目录里已有这个版本，但 \(file.path) 校验失败。原文件没有改动，请换一个目录，或先移走旧文件再下载。") }
            done += file.size
            // 还要补下时进度留给下载，这里不报。
            if absent.isEmpty { progress(done, bytes) }
        }
    }

    /// 把补下的文件逐个移进已有快照，配置文件最后放。不覆盖已有内容。
    private func fill(_ snapshot: URL, from stage: URL) throws {
        let fm = FileManager.default
        for file in files.sorted(by: { ($0.path == configPath ? 1 : 0) < ($1.path == configPath ? 1 : 0) }) {
            let target = snapshot.appendingPathComponent(file.path)
            try fm.createDirectory(at: target.deletingLastPathComponent(), withIntermediateDirectories: true)
            if (try? fm.destinationOfSymbolicLink(atPath: target.path)) != nil, !fm.fileExists(atPath: target.path) {
                try fm.removeItem(at: target)
            }
            try fm.moveItem(at: stage.appendingPathComponent(file.path), to: target)
        }
        try fm.removeItem(at: stage)
    }

    /// 留一点余量，避免刚好写满后系统和其他程序也无法工作。
    var spareSpace: Int64 { min(200 << 20, total / 10) }

    /// 还差多少字节；nil 表示够用或无法得知。
    func missingSpace(root: URL, available: Int64?) -> Int64? {
        guard let available, let job = remaining(root: root) else { return nil }
        let partial = ReleaseStorage.size(base(root)
            .appendingPathComponent(ReleaseStorage.folder(repository))
            .appendingPathComponent(ReleaseStorage.partialPrefix + job.digest))
        let needed = max(0, job.total - partial) + job.spareSpace
        return needed > available ? needed - available : nil
    }

    /// 补缺时放在已有快照所在的那一处，否则按新模型的位置。
    private func base(_ root: URL) -> URL {
        guard let snapshot = snapshot(root) else { return ReleaseStorage.installBase(root) }
        return snapshot.deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
    }

    /// 同一修订也可能有不同的文件列表，避免把上次取消的旧文件一起发布。
    private var digest: String {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        // 只有字符串和整数，编码不会失败。
        let data = (try? encoder.encode(self)) ?? Data()
        return SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
    }

    /// 暂存目录与 snapshots 同盘。中断时只保留已写入的字节，所有文件通过校验后再一次性发布。
    @discardableResult
    func install(root: URL, mirror: String = "https://huggingface.co", chunkSize: Int64 = 8 << 20,
                 progress: @Sendable (Int64, Int64) -> Void = { _, _ in },
                 retrying: @Sendable (Int) -> Void = { _ in },
                 check: @Sendable (URL) throws -> Void = { _ in },
                 available: @Sendable (URL) -> Int64? = { ReleaseStorage.volume(at: $0).available },
                 pause: @Sendable (Int) async throws -> Void = { try await Task.sleep(for: .seconds(1 << $0)) },
                 fetch: @Sendable (URLRequest) async throws -> Chunk = Self.request) async throws -> Outcome {
        do {
            return try await run(root: root, mirror: mirror, chunkSize: chunkSize, progress: progress, retrying: retrying,
                                 check: check, available: available, pause: pause, fetch: fetch)
        } catch where ReleaseStorage.isDiskFull(error) {
            throw Failure("磁盘空间不足：模型目录所在的磁盘已满。已下载的部分会保留，请腾出空间后继续。")
        } catch let error as URLError where error.code == .cannotWriteToFile {
            throw Failure("磁盘空间不足：系统临时目录写不下分块，请腾出启动磁盘空间后继续。")
        }
    }

    private static func site(_ mirror: String) throws -> URL {
        guard let site = URL(string: mirror), site.scheme == "https", site.host?.isEmpty == false,
              site.user == nil, site.password == nil, site.query == nil, site.fragment == nil
        else { throw Failure("请使用不带凭据的 HTTPS 下载地址。") }
        return site
    }

    /// 外置盘掉线后同名目录会落到启动磁盘上，先确认挂载点还在。
    static func requireMounted(_ root: URL) throws {
        let root = root.standardizedFileURL.resolvingSymlinksInPath()
        guard root.path.hasPrefix("/Volumes/") else { return }
        let volume = URL(fileURLWithPath: "/" + root.pathComponents.dropFirst().prefix(2).joined(separator: "/"))
        guard (try? volume.resourceValues(forKeys: [.isVolumeKey]).isVolume) == true
        else { throw Failure("模型所在的外置盘未连接，请连接后继续。") }
    }

    private func run(root: URL, mirror: String, chunkSize: Int64, progress: @Sendable (Int64, Int64) -> Void,
                     retrying: @Sendable (Int) -> Void, check: @Sendable (URL) throws -> Void,
                     available: @Sendable (URL) -> Int64?, pause: @Sendable (Int) async throws -> Void,
                     fetch: @Sendable (URLRequest) async throws -> Chunk) async throws -> Outcome {
        try validate(repository: repository)
        let site = try Self.site(mirror)
        guard (1...(64 << 20)).contains(chunkSize) else { throw Failure("下载分块大小无效。") }
        let fm = FileManager.default
        let root = root.standardizedFileURL.resolvingSymlinksInPath()
        try Self.requireMounted(root)
        try fm.createDirectory(at: root, withIntermediateDirectories: true)
        let existing = snapshot(root), job = remaining(root: root)
        if let existing {
            try verifyPresent(in: existing, except: Set(job?.files.map(\.path) ?? []), progress: progress)
            if job == nil {
                try check(existing)
                return .alreadyInstalled
            }
        }
        guard let job else { return .alreadyInstalled }
        if let missing = missingSpace(root: root, available: available(root)) {
            throw Failure("磁盘空间不足：还差 \(ByteCountFormatter.string(fromByteCount: missing, countStyle: .file))，没有开始下载。")
        }
        let base = base(root)
        func child(_ dir: URL, _ component: String, directory: Bool = false) throws -> URL {
            let url = dir.appendingPathComponent(component, isDirectory: directory)
            if (try? fm.destinationOfSymbolicLink(atPath: url.path)) != nil {
                throw Failure("下载路径包含符号链接，请改用独立的可写目录。")
            }
            if directory && !fm.fileExists(atPath: url.path) { try fm.createDirectory(at: url, withIntermediateDirectories: false) }
            return url
        }
        let repo = try child(base, ReleaseStorage.folder(repository), directory: true)
        let snapshots = try child(repo, "snapshots", directory: true)
        let target = try child(snapshots, revision)
        let lock = open(repo.path, O_RDONLY)
        guard lock >= 0 else { throw Failure("无法打开模型目录。") }
        defer { close(lock) }
        guard flock(lock, LOCK_EX | LOCK_NB) == 0 else { throw Failure("该模型正在下载，请稍后再试。") }
        let stage = try child(repo, ReleaseStorage.partialPrefix + job.digest, directory: true)
        let totalBytes = job.total
        var completed: Int64 = 0
        for file in job.files {
            try Task.checkCancellation()
            var url = stage
            let parts = file.path.components(separatedBy: "/")
            for part in parts.dropLast() { url = try child(url, part, directory: true) }
            url = try child(url, parts.last!)
            let remote = site.appendingPathComponent("\(repository)/resolve/\(revision)/\(file.path)")
            try await download(file, to: url, from: remote, chunkSize: chunkSize,
                               progress: { progress(completed + $0, totalBytes) }) {
                try await Self.fetchWithRetry($0, retrying: retrying, pause: pause, fetch: fetch)
            }
            completed += file.size
            progress(completed, totalBytes)
        }
        guard Set(try fm.subpathsOfDirectory(atPath: stage.path)) == job.expectedPaths
        else { throw Failure("暂存目录含有清单外文件，请检查后重试。") }
        if let existing {
            try Task.checkCancellation()
            try job.fill(existing, from: stage)
            try check(existing)
            return .downloaded
        }
        try check(stage)
        try Task.checkCancellation()
        try fm.moveItem(at: stage, to: target)
        return .downloaded
    }

    private var expectedPaths: Set<String> {
        files.reduce(into: Set(files.map(\.path))) { result, file in
            var directory = (file.path as NSString).deletingLastPathComponent
            while !directory.isEmpty {
                result.insert(directory)
                directory = (directory as NSString).deletingLastPathComponent
            }
        }
    }

    /// 从已有长度续传一个文件，写完校验。
    private func download(_ file: File, to url: URL, from remote: URL, chunkSize: Int64, progress: (Int64) -> Void,
                          fetch: (URLRequest) async throws -> Chunk) async throws {
        let fm = FileManager.default
        if !fm.fileExists(atPath: url.path) {
            // 用 POSIX 创建，写满时能拿到准确的错误码。
            let created = open(url.path, O_WRONLY | O_CREAT | O_EXCL, 0o644)
            guard created >= 0 else { throw NSError(domain: NSPOSIXErrorDomain, code: Int(errno)) }
            close(created)
        }
        let attributes = try fm.attributesOfItem(atPath: url.path)
        guard attributes[.type] as? FileAttributeType == .typeRegular,
              attributes[.referenceCount] as? Int == 1 else { throw Failure("暂存文件类型异常。") }
        let handle = try FileHandle(forWritingTo: url)
        defer { try? handle.close() }
        var offset = Int64(try handle.seekToEnd())
        if offset > file.size { try handle.truncate(atOffset: 0); offset = 0 }
        while offset < file.size {
            try Task.checkCancellation()
            progress(offset)
            let end = min(file.size, offset + chunkSize) - 1
            var request = URLRequest(url: remote)
            request.setValue("bytes=\(offset)-\(end)", forHTTPHeaderField: "Range")
            request.setValue("identity", forHTTPHeaderField: "Accept-Encoding")
            let chunk = try await fetch(request)
            try Task.checkCancellation()
            if chunk.status == 200 && chunk.data.count == file.size {
                try handle.truncate(atOffset: 0)
                offset = 0
            } else if chunk.status != 206 || chunk.range != "bytes \(offset)-\(end)/\(file.size)"
                        || chunk.data.count != end - offset + 1 {
                throw Failure("服务器返回了错误的文件范围，未追加数据。")
            }
            try handle.write(contentsOf: chunk.data)
            offset += Int64(chunk.data.count)
        }
        try handle.synchronize()
        guard try Self.verify(url, file: file) else {
            try handle.truncate(atOffset: 0)
            throw Failure("\(file.path) 校验失败，请重新下载该文件。")
        }
    }
}
