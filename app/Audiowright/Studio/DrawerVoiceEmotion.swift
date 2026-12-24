// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import AWCore
import SwiftUI

/// 抽屉里的“声音与情绪”：单句换声音、情绪下拉、强度滑块。改了就置过时重做。
/// 单人模式或声音不支持情绪时，情绪控件置灰并说明原因。
struct DrawerVoiceEmotion: View {
    @Environment(AppModel.self) private var model
    @Environment(\.palette) private var p
    let store: ProjectStore
    let segment: SegmentInfo
    @State private var intensity: Double = 0.5

    static let emotions: [Emotion] = [.neutral, .happy, .sad, .angry, .fearful, .surprised, .disgusted, .tender,
                                      .serious, .excited]

    private var reason: String? { store.emotionDisabledReason(segment) }
    private var emotion: Emotion { segment.emotion ?? .neutral }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .top, spacing: 12) {
                InspectorField(label: "声音") { voicePicker }.frame(maxWidth: .infinity)
                InspectorField(label: "情绪") {
                    DropdownField(title: emotionLabelZh(emotion: emotion), items: Self.emotions,
                                  label: { emotionLabelZh(emotion: $0) }) { e in commit(e, intensity) }
                        .disabled(reason != nil)
                        .opacity(reason != nil ? 0.45 : 1)
                }
                .frame(maxWidth: .infinity)
                InspectorField(label: "强度 \(Int(intensity * 100))%") {
                    Slider(value: $intensity, in: 0...1) { editing in if !editing { commit(emotion, intensity) } }
                        .frame(height: 34)
                        .disabled(reason != nil || emotion == .neutral)
                        .opacity(reason != nil ? 0.45 : 1)
                }
                .frame(maxWidth: .infinity)
            }
            if let reason {
                HStack(spacing: 5) {
                    Image(systemName: "info.circle").font(.system(size: 11))
                    Text(reason).font(.system(size: 11.5))
                }
                .foregroundStyle(p.text3)
            }
        }
        .onAppear { intensity = Double(segment.intensity ?? 0.5) }
        .onChange(of: segment.intensity) { _, new in intensity = Double(new ?? 0.5) }
    }

    private var voicePicker: some View {
        let current = VoiceCatalog.option(store.effectiveVoice(segment))
        let follow = store.narrationMode == .multi ? "跟随角色" : "跟随书的声音"
        let title = segment.voiceOverride == nil ? "\(follow)（\(current.name)）" : current.name
        let items = [VoiceOption?.none] + VoiceCatalog.choices(language: store.summary.language,
                                                              localOnly: model.voicesLocalOnly).map(Optional.some)
        return DropdownField(title: title, ball: p.role(current.colorIndex), items: items,
                             group: { $0?.group }, label: { $0.map { "\($0.name) · \($0.detail)" } ?? follow }) { v in
            Task {
                await model.previewSwitch(.segment(segmentId: segment.id, voiceId: v?.id))
            }
        }
    }

    private func commit(_ e: Emotion, _ value: Double) {
        guard e != segment.emotion || Float(value) != segment.intensity else { return }
        Task {
            await store.setEmotion(segment.id, e, intensity: Float(value))
            model.afterEdit()
        }
    }
}
