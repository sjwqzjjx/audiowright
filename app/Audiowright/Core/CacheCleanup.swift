// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import Foundation
import Observation

/// 设置 → 存放位置 → 清理缓存：统计当前项目的缓存占用和可回收大小，用户确认后在后台清理。
/// 统计用项目自己的只读连接，清理交给渲染线程（不会删到正在写的文件）。项目关闭时不自动清理。
@Observable
@MainActor
final class CacheCleanup {
    enum Phase: Equatable {
        case idle
        case measuring
        case measured(CacheUsage)
        case cleaning
        /// 回收的字节数、文件数，以及清理后的占用。
        case cleaned(bytes: UInt64, files: UInt32, after: CacheUsage)
        /// 导出正在进行（核心持着清理锁）：这一轮跳过，什么也没删。
        case deferredForExport
        case failed(String)
    }

    private(set) var phase: Phase = .idle
    /// 已点“清理缓存…”，等确认。
    private(set) var confirming = false

    var isBusy: Bool { phase == .measuring || phase == .cleaning }

    func reset() {
        phase = .idle
        confirming = false
    }

    func measure(store: ProjectStore) async {
        phase = .measuring
        confirming = false
        let project = store.project
        do {
            let usage = try await Task.detached { try project.cacheUsage() }.value
            phase = .measured(usage)
        } catch {
            phase = .failed("统计缓存占用失败：\(CoreErrorText.message(error))")
        }
    }

    func askConfirm() {
        guard case .measured(let u) = phase, u.reclaimableBytes > 0 else { return }
        confirming = true
    }

    func cancelConfirm() { confirming = false }

    /// 清理没被任何句子引用的缓存文件（旧版本、换档位 / 换声音前的录音、写了一半的临时文件）。
    /// 导出（本 App、其他窗口或进程）持有清理锁时核心跳过本轮并返回 skipped，界面改为说明稍后再清理。
    func clean(store: ProjectStore, renderer: RenderController?) async {
        confirming = false
        guard let renderer, renderer.isRunning else {
            phase = .failed("渲染器没有在运行，不能清理；请先在制作页点“重试连接”")
            return
        }
        phase = .cleaning
        let project = store.project
        do {
            let stats = try await renderer.gcCache()
            // skipped：核心发现导出（可能来自其他窗口或进程）正持有清理锁，本轮没清理
            if stats.skipped {
                phase = .deferredForExport
                return
            }
            let after = try await Task.detached { try project.cacheUsage() }.value
            phase = .cleaned(bytes: stats.removedBytes, files: stats.removedFiles, after: after)
        } catch {
            phase = .failed("清理缓存失败：\(CoreErrorText.message(error))")
        }
    }

    /// 界面上的一行说明。
    static func summary(_ phase: Phase) -> String {
        switch phase {
        case .idle: return ""
        case .measuring: return "正在统计缓存占用…"
        case .measured(let u):
            return u.reclaimableBytes == 0
                ? "缓存占用 \(bytes(u.totalBytes))，没有可以清理的旧文件"
                : "缓存占用 \(bytes(u.totalBytes))，其中 \(bytes(u.reclaimableBytes))（\(u.reclaimableFiles) 个文件）可以回收"
        case .cleaning: return "正在清理…（合成会短暂停一下）"
        case .cleaned(let b, let n, let after):
            return "已回收 \(bytes(b))（\(n) 个文件），现在缓存占用 \(bytes(after.totalBytes))"
        case .deferredForExport: return "正在导出，稍后再清理"
        case .failed(let message): return message
        }
    }

    /// 1000 → “1 KB”，5 MiB → “5.0 MB”。
    static func bytes(_ n: UInt64) -> String {
        let kb = Double(n) / 1024, mb = kb / 1024, gb = mb / 1024
        if gb >= 1 { return String(format: "%.1f GB", gb) }
        if mb >= 1 { return String(format: "%.1f MB", mb) }
        return "\(Int(kb.rounded())) KB"
    }
}
