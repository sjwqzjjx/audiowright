// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

struct MixInspector: View {
    let clip: MixClip
    let session: MixSession
    let replace: (MixClip) -> Void
    @State private var draft: MixSettings
    @State private var first: Int64?
    @State private var last: Int64?

    private var edited: MixSession.Draft {
        var value = MixSession.Draft(clip)
        (value.settings, value.first, value.last) = (draft, first, last)
        return value
    }

    init(clip: MixClip, session: MixSession, replace: @escaping (MixClip) -> Void) {
        self.clip = clip
        self.session = session
        self.replace = replace
        let kept = session.draft(for: clip)
        _draft = State(initialValue: kept.settings)
        _first = State(initialValue: kept.first)
        _last = State(initialValue: kept.last)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text(draft.name).font(.headline).lineLimit(1)
                Text("\(Double(draft.frames)/48000, specifier: "%.2f") 秒").foregroundStyle(.secondary)
                Spacer()
                Button("替换素材") { replace(clip) }
                Button("移除", role: .destructive) { Task { await session.remove(clip.id) } }
            }
            if let issue = session.issue(for: clip.id) {
                Label(issue.message, systemImage: "exclamationmark.triangle").font(.caption).foregroundStyle(.orange)
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    position
                    Divider()
                    control("增益", $draft.gainDb, -60...12, "dB")
                    control("声像", $draft.pan, -1...1, "左 −1　右 1", step: 0.05)
                    control("闪避", $draft.duckDb, 0...24, "dB")
                    HStack {
                        number("淡入", $draft.fadeInMs)
                        number("淡出", $draft.fadeOutMs)
                        Toggle("保留自然尾音", isOn: $draft.freeTail)
                    }
                    if draft.looping {
                        HStack {
                            number("循环起点", loopTime($draft.loopStart))
                            number("终点", loopTime($draft.loopEnd))
                            number("交叉淡化", $draft.crossfadeMs)
                        }
                        Text("终点为 0 时循环至素材末尾。交叉淡化最长为循环区间的一半。")
                            .font(.caption).foregroundStyle(.secondary)
                    }
                    DisclosureGroup("闪避包络") {
                        HStack {
                            number("预读", $draft.lookaheadMs)
                            number("攻击", $draft.attackMs)
                            number("保持", $draft.holdMs)
                            number("释放", $draft.releaseMs)
                        }
                        Text("闪避为 0 时保持原音量。").font(.caption).foregroundStyle(.secondary)
                    }
                }.padding(.trailing, 8)
            }
            HStack {
                Button(clip.settings.muted ? "取消静音" : "静音", systemImage: clip.settings.muted ? "speaker.wave.2" : "speaker.slash") {
                    draft.muted.toggle()
                    save()
                }
                Spacer()
                Text(edited == MixSession.Draft(clip) ? "滑块松开后生效" : "有修改未应用")
                    .font(.caption).foregroundStyle(edited == MixSession.Draft(clip) ? Color.secondary : .orange)
                Button("应用修改") { save() }.buttonStyle(.borderedProminent)
            }
        }.padding(.leading, 12).disabled(session.busy)
            .onChange(of: edited) { _, value in session.keep(value, for: clip) }
    }

    private var position: some View {
        VStack(alignment: .leading, spacing: 9) {
            MixLinePicker(label: "起始句", lines: session.lines, value: $first)
            HStack {
                Picker("范围", selection: $draft.rangeMode) {
                    Text("单次").tag("once")
                    Text("固定时长").tag("fixed")
                    Text("双锚点").tag("range")
                    Text("跟随场景").tag("scene")
                    Text("至章末").tag("chapter")
                }.frame(maxWidth: 185)
                number("偏移", $draft.offsetMs)
                if draft.rangeMode == "fixed" { number("时长", $draft.durationMs) }
                if draft.rangeMode != "once" { Toggle("循环", isOn: $draft.looping) }
            }
            if draft.rangeMode == "range" {
                MixLinePicker(label: "结束句", lines: session.lines, value: $last)
            }
        }
        .onChange(of: draft.rangeMode) { _, mode in
            if mode == "once" { draft.looping = false }
            draft.freeTail = mode == "once"
        }
    }

    private func number<T: BinaryInteger & FixedWidthInteger>(_ name: String, _ value: Binding<T>) -> some View {
        HStack(spacing: 4) {
            Text(name)
            TextField(name, value: Binding<Int64>(
                get: { Int64(clamping: value.wrappedValue) },
                set: { value.wrappedValue = T(clamping: $0) }
            ), format: .number.grouping(.never)).frame(minWidth: 48, maxWidth: 76)
            Text("ms").foregroundStyle(.secondary)
        }.font(.callout)
    }

    private func loopTime(_ frames: Binding<UInt64>) -> Binding<UInt64> {
        Binding(get: { frames.wrappedValue / 48 },
                set: { frames.wrappedValue = min(UInt64(draft.frames), min($0, 43_200_000) * 48) })
    }

    private func control(_ label: String, _ value: Binding<Float>, _ range: ClosedRange<Float>,
                         _ unit: String, step: Float = 0.5) -> some View {
        HStack {
            Text(label)
            Slider(value: value, in: range, step: step, onEditingChanged: { if !$0 { save() } })
                .accessibilityLabel(label)
            Text("\(value.wrappedValue, specifier: "%.2f") \(unit)").monospacedDigit().font(.caption)
                .frame(width: 124, alignment: .trailing)
        }
    }

    private func save() {
        Task { await session.save(clip.id, first: first, last: last, settings: draft) }
    }
}
