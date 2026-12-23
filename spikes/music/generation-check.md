<!-- SPDX-License-Identifier: Apache-2.0 -->
<!-- Copyright 2026 The Audiowright Authors -->

# M6-07 本机生成复验

现有 InferenceService 统一分配内存和通道。配乐依次启动 `ace-lm`、`ace-synth`，音效启动 `aw-sfx-worker`。每次生成结束后退出，抢占时等待进程退出再归还预算。打开面板、恢复内存和重连均不会自动生成。

## 工具与模型

在 InferenceService 的构建脚本中运行 `/bin/bash "$SRCROOT/../spikes/music/embed-generation.sh"`。默认读取 `~/aw-thirdparty/acestep.cpp/build` 和 `spikes/InferenceSpikes/.build-xc/Build/Products/Release/sfx-spike`。可用 `AW_ACE_BUILD` 指向构建目录、`AW_SFX_WORKER` 指向可执行文件。MOSS 复用 TTS 的 `Contents/Resources/mlx-swift_Cmlx.bundle`。脚本只复制和签名本机工具，缺少某一类工具时跳过该类。音效工具用 `scripts/build-sfx-tool.sh` 编译，清理过 spikes 构建目录后要重跑。

工具的 SHA-256 与最低系统登记在 [optional-tools.json](../../release/optional-tools.json)，对不上的不嵌入。重新编译并审核后用 `scripts/m7-optional-tools.py record ace|sfx <目录>` 更新登记。`AW_OPTIONAL_TOOLS` 控制行为：`auto`（开发默认）嵌入已登记的工具，最低系统高于 App 时只打警告；`off`（`m7-build.sh` 默认）不嵌入；`require` 任一不符即构建失败。现有 ACE-Step 二进制最低系统为 27.2，不能放进声明支持 macOS 14 的发行包。

选择 Hugging Face 缓存根目录，支持其下的 `hub` 和 `cache`。配乐使用 `Serveurperso/ACE-Step-1.5-GGUF`，音效使用 `mlx-community/MOSS-SoundEffect-v2.0-4bit`。临时工作目录中的 tokenizer 链接指向本机文件，原快照保持不变。

配乐需要 5056 MB 总预算，音效需要 9984 MB 总预算且物理内存至少 16 GiB。两项均已包含 256 MB 播放预留。16 GiB 机器默认给推理分配 8192 MB，默认设置下使用素材库或导入音效。

## 离线复验

从仓库根目录执行。将 `xpc` 设为已嵌入工具和 MLX 资源的服务包路径，`models` 设为缓存根目录。若要保留 WAV，将 `AW_GENERATION_TEST_OUT` 设为已创建的空目录。

```sh
AW_GENERATION_TEST_BIN="$xpc/Contents/MacOS" AW_GENERATION_TEST_MODELS="$models" \
    swift test --package-path app/Packages/AWInference --disable-automatic-resolution \
    --scratch-path "$(mktemp -d)" --filter localGeneration
```

测试使用固定合成描述、种子 42 和 16384 MB 调度预算。每个模型先在加载时注入 critical，确认取消和预算归还，再发出 normal 并重新生成。ACE 的序列上限为 4096，VAE 分块为 512。MOSS 使用 100 步和 512 MB 缓存上限。

| 2026-12-22 两轮实测 | WAV 时长 | 总耗时 | 子进程采样峰值 | 抢占至退出 |
| --- | ---: | ---: | ---: | ---: |
| ACE-Step 1.5 Turbo · 666ac702 | 60 秒 | 20.95–31.62 秒 | 3276–3288 MB | 66.7–67.6 毫秒 |
| MOSS-SoundEffect · 51d53e8b | 5 秒 | 38.28–45.90 秒 | 8354–8827 MB | 18.1–67.7 毫秒 |

每 40 毫秒读取子进程的物理内存占用和历史峰值。两阶段配乐取较大值。该测量不含宿主、其他工作进程和系统内存，未覆盖 8 GiB、16 GiB 实机或人工听感评估。
