# AWCore

Rust 核心（`core/aw-ffi`）的 Swift 包装。

`AWCoreFFI.xcframework` 和 `Sources/AWCore/awcore.swift` 是生成的，不进 git。新克隆仓库或改了 Rust 代码后，先在仓库根目录运行：

```bash
scripts/build-core.sh
```

否则 `swift build` / `swift test` 会报找不到 `AWCoreFFI.xcframework`。手写的扩展（如 `TtsAudio+Samples.swift`）放在同一目录，不要改生成的 `awcore.swift`。
