// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import Foundation

/// 一帧：JSON 头 + 二进制负载（可为空）。
public struct Frame: Sendable, Equatable {
    public var header: Data
    public var payload: Data

    public init(header: Data, payload: Data) {
        self.header = header
        self.payload = payload
    }
}

public enum FrameError: Error, Equatable {
    case headerTooLarge(Int)
    case payloadTooLarge(Int)
    case malformedHeader(String)
    case encodingFailed(String)
}

/// 帧格式：u32be(N1) + 头(N1 字节 JSON) + u32be(N2) + 负载(N2 字节)。
public enum FrameCodec {
    public static let maxHeaderBytes = 1 << 20
    public static let maxPayloadBytes = 64 << 20

    public static func encode(_ frame: Frame) -> Data {
        var out = Data(capacity: 8 + frame.header.count + frame.payload.count)
        out.append(lengthBytes(frame.header.count))
        out.append(frame.header)
        out.append(lengthBytes(frame.payload.count))
        out.append(frame.payload)
        return out
    }

    /// 30 秒参考音频超出 JSON 头上限。走帧负载，仍允许 WorkerJob 单独用 Codable 往返。
    public static func encode(_ message: SchedulerToWorker) throws(FrameError) -> Data {
        guard case .synthesize(var job) = message, let pcm = job.referencePCM else {
            return try encode(message, payload: Data())
        }
        job.referencePCM = nil
        return try encode(SchedulerToWorker.synthesize(job), payload: pcm)
    }

    public static func decode(_ type: SchedulerToWorker.Type, from frame: Frame) throws(FrameError) -> SchedulerToWorker {
        let message = try decodeHeader(type, from: frame)
        guard !frame.payload.isEmpty else { return message }
        guard case .synthesize(var job) = message, job.referencePCM == nil else {
            throw .malformedHeader("参考音频负载重复或不适用于该消息")
        }
        job.referencePCM = frame.payload
        return .synthesize(job)
    }

    /// 编码消息并检查发送侧上限，避免长度字段回绕。
    public static func encode<M: Encodable>(_ message: M, payload: Data = Data()) throws(FrameError) -> Data {
        let header: Data
        do {
            header = try JSONEncoder().encode(message)
        } catch {
            throw .encodingFailed(String(describing: error))
        }
        guard header.count <= maxHeaderBytes else { throw .headerTooLarge(header.count) }
        guard payload.count <= maxPayloadBytes else { throw .payloadTooLarge(payload.count) }
        return encode(Frame(header: header, payload: payload))
    }

    public static func decode<M: Decodable>(_ type: M.Type, from frame: Frame) throws(FrameError) -> M {
        try decodeHeader(type, from: frame)
    }

    private static func decodeHeader<M: Decodable>(_ type: M.Type, from frame: Frame) throws(FrameError) -> M {
        do {
            return try JSONDecoder().decode(type, from: frame.header)
        } catch {
            throw .malformedHeader(String(describing: error))
        }
    }

    private static func lengthBytes(_ n: Int) -> Data {
        let v = UInt32(truncatingIfNeeded: n)
        return Data([UInt8(v >> 24 & 0xff), UInt8(v >> 16 & 0xff), UInt8(v >> 8 & 0xff), UInt8(v & 0xff)])
    }
}

/// 流式解码器：喂入任意切分的字节，吐出完整的帧。
/// 一旦抛错，解码器不可再用（调用方应视为对端崩溃）。
public struct FrameDecoder: Sendable {
    private enum Stage { case headerLength, header(Int), payloadLength, payload(Int) }

    private var buffer = Data()
    private var stage: Stage = .headerLength
    private var pendingHeader = Data()

    public init() {}

    /// 读到长度字段就检查上限，不等数据到齐。
    public mutating func append(_ bytes: Data) throws(FrameError) -> [Frame] {
        buffer.append(bytes)
        var frames: [Frame] = []
        while true {
            switch stage {
            case .headerLength:
                guard let n = takeLength() else { return frames }
                guard n <= FrameCodec.maxHeaderBytes else { throw .headerTooLarge(n) }
                stage = .header(n)
            case .header(let n):
                guard buffer.count >= n else { return frames }
                pendingHeader = take(n)
                stage = .payloadLength
            case .payloadLength:
                guard let n = takeLength() else { return frames }
                guard n <= FrameCodec.maxPayloadBytes else { throw .payloadTooLarge(n) }
                stage = .payload(n)
            case .payload(let n):
                guard buffer.count >= n else { return frames }
                frames.append(Frame(header: pendingHeader, payload: take(n)))
                pendingHeader = Data()
                stage = .headerLength
            }
        }
    }

    /// EOF 时为 true 表示最后一帧被截断。
    public var hasPartialFrame: Bool {
        if case .headerLength = stage { return !buffer.isEmpty }
        return true
    }

    private mutating func take(_ n: Int) -> Data {
        let chunk = Data(buffer.prefix(n))
        buffer = Data(buffer.dropFirst(n))
        return chunk
    }

    private mutating func takeLength() -> Int? {
        guard buffer.count >= 4 else { return nil }
        let b = Array(buffer.prefix(4))
        buffer = Data(buffer.dropFirst(4))
        return Int(UInt32(b[0]) << 24 | UInt32(b[1]) << 16 | UInt32(b[2]) << 8 | UInt32(b[3]))
    }
}
