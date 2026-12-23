// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 The Audiowright Authors

import SwiftUI

/// 空书架和“关于”共用同一个入口。每次新建副本，不覆盖之前编辑过的示例。
struct ReleaseSampleButtons: View {
    @Environment(AppModel.self) private var model
    @State private var busy = false
    @State private var error: String?

    var body: some View {
        VStack(alignment: .leading) {
            HStack {
                ForEach(ReleaseSample.allCases, id: \.rawValue) { sample in
                    Button(sample.rawValue) {
                        busy = true
                        error = nil
                        let directory = model.settings.projectsDirectory
                        Task {
                            defer { busy = false }
                            do {
                                let target = await model.settings.renderProfile.resolved().profile.presetKey
                                let url = try await sample.create(in: directory, profile: target)
                                model.showSettings = false
                                await model.open(url: url)
                            } catch { self.error = error.localizedDescription }
                        }
                    }
                    .disabled(busy || model.isOpening)
                }
                if busy { ProgressView().controlSize(.small); Text("正在本机朗读示例…") }
            }
            if let error { Text(error).foregroundStyle(.red) }
        }
    }
}
