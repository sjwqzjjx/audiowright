<!-- SPDX-License-Identifier: Apache-2.0 -->
<!-- Copyright 2026 The Audiowright Authors -->

# 声剧坊发布与复验

[English](README.en.md) · [故障矩阵与发布门槛](verification.md) · [匿名回放结果](results.tsv) · [夹具 SHA-256](fixtures.sha256)

面向 Apple 芯片，部署目标为 macOS 14。只在 macOS 27.2 上完整运行过（27.0.1 上只跑过不带模型的自动测试），**更低版本均未在真机验证**。推理工作进程要用的 Swift 兼容库从 macOS 26 起才随系统提供，所以包里自带一份，打包时逐个核对依赖在 macOS 14 上找得到。对外发布前仍需在 macOS 14 或 15 真机上合成一次。这里记录开发候选版的本地复验。尚未做 Developer ID 签名和公证，未对外发布，也未验证真实付费服务。

构建需要 Xcode 27.3（Swift 6.4.4）。mlx-swift 和 mlx-audio-swift 要求 Swift 6.3，锁定的 swift-collections 1.7.6 要求 6.4，所以 Xcode 26 及更早版本不能按锁定的依赖编译。工具版本固定在 [m7-tools.env](../scripts/m7-tools.env)，`scripts/m7-ci.sh tools` 核对。

## 从干净目录开始

在仓库根运行。默认从 HEAD 导出当前提交，指定的目标目录必须尚不存在。并行开发时可在原仓库改用 `scripts/m7-clean.py --working-tree "$work/source"`，包含未提交改动和白名单新增源码。两种方式都排除本机 docs、构建目录、生成绑定和外部模型。仅纳入 spikes 下被工程直接调用的 `music/embed-generation.sh`。复制后没有 Git 元数据，须从原仓库再次导出。

```sh
work=$(mktemp -d)
scripts/m7-clean.py "$work/source"
cd "$work/source"
export CARGO_TARGET_DIR="$work/target"
export CARGO_PROFILE_RELEASE_BUILD_OVERRIDE_STRIP=none
shasum -a 256 -c release/fixtures.sha256
scripts/m7-matrix.sh "$work/results"
```

矩阵要求 Rust 依赖已缓存，回放仅绑定本机端口。独立下载测试用 `scripts/m7-swift-test.sh`。矩阵把结果分为 PASS、PARTIAL（有跳过）、SKIP（一项都没运行）和 FAIL，并列出各自的数量。

日常测试只在本机跑。GitHub 上的 CI 不随推送或 PR 触发，只能手动运行，在 `xcode-27` 镜像上分三路。2026-12-23 三路在同一次运行里全部通过（macOS 27.0.1），需要真模型的测试在那里跳过。它不使用服务凭据，检出时不保留 Git 凭据，只有依赖准备和包解析需要公开网络，不下载模型、不调用云端推理，也没有签名和发布步骤。App 一路默认运行全部测试。需要模型或显式开关的测试登记在 [m7-expected-skips.txt](../scripts/m7-expected-skips.txt)，Rust、Swift、桥接和 App 各路出现未登记的跳过都会失败。初次准备可在专用构建机联网执行下面命令，避免对正在使用的第三方副本重新打补丁。

```sh
rustup target add aarch64-apple-darwin
(cd core && cargo fetch --locked)
scripts/setup-mlx-audio-swift.sh
scripts/m7-ci.sh rust
scripts/m7-ci.sh swift
scripts/m7-ci.sh bridge
scripts/m7-ci.sh app
```

后两步仅限隔离目录，会生成桥接、XCFramework、Xcode 工程并运行 XCTest。只构建 App 时，在准备 MLX 和 bridge 后运行以下命令。

```sh
(cd app && xcodegen generate && xcodebuild build -scheme Audiowright -configuration Release \
    -skipMacroValidation -destination 'platform=macOS' -derivedDataPath .build-xc)
```

本机所用工具为 Xcode 27.3、Rust 1.95.0、Swift 6.4.4、Python 3.13.14、XcodeGen 2.49.1、UniFFI 0.33.0。MLXAudio 使用 v0.2.2 的 ea001a10 加 `third_party/patches/mlx-audio-swift`。Rust 依赖锁定在 core/Cargo.lock，Swift 依赖锁定在 app/Package.resolved，生成工程时自动放入。升级依赖后重新运行 `scripts/m7-notices.py` 更新第三方声明。

## 夹具和本机示例

- [公版来源与处理](../core/testdata/SOURCE.md)记录了《西游记》Gutenberg 23962 和 Pride and Prejudice 1342 的截取方式。内置示例取短段，中文转为简体并节写，调整引号与分段。可在空书架或设置 → 关于打开。每次另建普通项目，选角后调用系统 say 生成音频，完成后可播放、修改、删除。需安装对应系统语音，编辑后重合成需要本机模型。发行包不随附系统语音生成的音频。
- 原创 Harbor 正文在 `core/testdata/m3/harbor.txt`，由 `python3 -I scripts/m3-import-fixtures.py` 重建 EPUB 与文字层 PDF。CI 在隔离检出中比对重建前后的摘要。
- [短篇选角来源](../scripts/fixtures/casting/SOURCES.md)列出原创中文、公版英文和金标。[长篇选角](../scripts/fixtures/casting-long/README.md)包含两本原创跨章样本。火山响应在 `core/aw-cloud/tests/fixtures/volc`，配合本机模拟服务重放。摘要文件含上述输入和来源说明，更新时逐项审核差异。
- 打开书后按 ⌘5，选择要编辑的章节。可导入立体声素材或选用内置 CC0 素材，定位到句子后试听、调音和分轨导出。独立对白母带可导出 WAV 和 SRT，正式有声书沿用逐句缓存。

## 模型下载

设置 → 模型中选择模型。没有指定过模型目录时，点下载会先要求选择目录，不会默认写进启动磁盘；开始前显示体积、所在磁盘和剩余空间并请用户确认，空间不足不会开始。随包提供五个 Qwen3 TTS 版本、Qwen3 ASR 0.6B、Silero VAD 和 DeepFilterNet 共八份固定修订清单，不包含权重。也可选取自行核对的 JSON。按“下载或继续”。可改用不带凭据的 HTTPS 镜像。站点会收到模型仓库、修订和文件名。应用逐块下载，网络中断自动重试五次，离开设置页不会中断。暂停或退出后重选相同清单可续传，不再需要的残留可在同一页清理。目录可以是 `hub` 本身或它的上一级，已有同一版本时只校验，不重复下载。服务器忽略 Range 时仅接受长度正确的完整响应。逐文件校验 SHA-256 和模型配置，最后将暂存目录移入 snapshots。已有同版文件校验失败会保留，先在独立目录排查。外置盘未挂载时不会开始，重新连接后再继续。已有快照只缺文件时，经确认后只补下缺少的，不改动已有文件。缓存里若有其他工具没下完的文件（`blobs/*.incomplete`），推理端不认这个模型，设置页会说明，并可在同一页清理当前模型的这类文件。两分钟内写过的可能仍在下载，不会清理。

发布维护者对获准使用的本地快照核对来源与许可后，生成清单。清单上的版本是 40 位小写快照，文件路径相对该快照。将输出作为同名资源放入 App 或让用户自行选取。此步骤不下载模型。

```sh
scripts/m7-model-manifest.py "$reviewed/models--mlx-community--Qwen3-TTS-12Hz-0.6B-Base-8bit/snapshots/$revision" \
    > qwen3-tts-0.6b-base-8bit.json
```

文件放在 `app/Audiowright/ModelManifests/`，按 `ReleaseModelChoice.rawValue` 命名。清单生成器跳过原始缓存中本地派生的文件。仅支持公开 HTTPS 资源。可选配乐和音效另需准备对应的本地工具与模型，见 [生成验证](../spikes/music/generation-check.md)。

## 打包和更新

用 `m7-build.sh` 构建打包用的 App。它按锁定的依赖构建，把主目录、仓库和构建目录换成固定前缀，关闭测试支持，核对第三方声明，默认不带可选生成工具。

```sh
scripts/m7-build.sh "$work/build"
app="$work/build/Build/Products/Release/Audiowright.app"
scripts/m7-package.sh qa "$app" "$work/qa"
scripts/m7-check-media.sh "$book" 2 2 "$subtitles"
```

`qa` 去掉调试记录后检查全部文件，再用临时签名加硬化运行时逐个签名，输出带 local-unverified 标记的 ZIP、DMG 和 SHA256SUMS，不提交公证。检查内容如下，任何一项不符即失败。

- 主程序、XPC、工作进程和 MLX 着色器齐全，没有模型、私有资料、测试包和调试符号。
- LICENSE、NOTICE 和 [第三方声明](../app/Audiowright/Legal/ThirdPartyNotices.txt)在包内，内容与仓库一致。带 Sparkle 时声明多一项，其余条目和许可正文不能少。界面在设置 → 关于打开。
- 所有可执行文件的最低系统不高于 App 声明的版本。
- 每个强依赖的动态库都能按 rpath 在包内找到，或在 [macOS 14 自带库清单](macos14-system-libraries.txt)里。不以构建机上有没有为准。
- 任何文件里都没有当前用户名、`/Users/`、`/Volumes/` 或系统临时目录下的路径，UTF-16 编码的也查。
- 每个可执行文件都启用硬化运行时，Team ID 一致，entitlement 与预期完全相同：主程序只有麦克风一项，XPC 和工作进程没有。唯一的例外是 `qa` 包：临时签名没有 Team ID，系统会拒绝加载包内的库，所以只在这种包里给工作进程放开库校验。发行包带上这一项会被拦下。

`scripts/m7-package.sh inspect` 只做前五项，适合检查已打包的 App。媒体检查需要 ffprobe、afinfo 和 Swift，参数依次为 M4B、预期章数、预期声道数和同一时间线的 SRT。

### 可选生成工具

配乐（ACE-Step）和音效（MOSS）工具由本机自行编译。嵌入脚本只接受摘要登记在 [optional-tools.json](optional-tools.json) 的二进制，来源不明的不嵌入。核对来源后用 `scripts/m7-optional-tools.py record ace|sfx 目录` 登记。

| `AW_OPTIONAL_TOOLS` | 用途 |
| --- | --- |
| `auto`（开发默认） | 嵌入已登记的工具，最低系统高于 App 时打出 warning |
| `off`（`m7-build.sh` 默认） | 不嵌入 |
| `require` | 摘要或最低系统任一不符即失败 |

当前登记的 ACE-Step 二进制最低系统为 27.2。以 14.0 为目标重新编译失败，它用到的 `std::from_chars` 浮点重载从 macOS 26 才提供，所以发行包不带它，除非先改上游代码或提高 App 的最低系统。

### 发行版

以下步骤需要 Developer ID 和公证账号，**至今没有实际执行过**。在独立检出中准备 Sparkle 2、HTTPS 更新源、Base64 编码的 32 字节公钥、版本和递增构建号。官方下载的 Sparkle 是临时签名，不需要事先重签：打包脚本会按 [Sparkle 的说明](https://sparkle-project.org/documentation/sandboxing/#code-signing)用本次的 Developer ID 由内到外重签框架和嵌套组件，再核对 Team ID、安全时间戳和 entitlement。

```sh
scripts/m7-release-project.py "$framework" "$feed" "$public_key" "$version" "$build_number"
AW_SPARKLE_LICENSE="$sparkle/LICENSE" scripts/m7-build.sh "$work/dist-build" AudiowrightDistribution
app="$work/dist-build/Build/Products/Release/Audiowright.app"
```

只有经授权的发布人员可以单独执行下面的命令，它会向 Apple 提交公证。身份须写全，例如 `Developer ID Application: 名称 (TEAMID)`，钥匙串里找不到唯一匹配时立即失败。CI 不执行此命令。

```sh
scripts/m7-package.sh distribution "$app" "$work/dist" "$identity" "$notary_profile"
swift scripts/m7-check-update.swift "$app" "$appcast" "$work/dist/Audiowright.zip"
```

带 Sparkle 的版本在启动时创建更新器，是否自动检查由设置 → 关于的开关决定。发行工程写入 `SUAllowsAutomaticUpdates=NO`，Sparkle 只提示新版本，不提供自动下载安装，打包检查会核对这一项。默认工程不链接 Sparkle，该处提示更新不可用。

公证和装订完成后，用受控的 Sparkle 发布工具为最终归档生成签名及 appcast。离线核对脚本要求 Sparkle 2 格式，每个构建号仅一个 item，版本在 sparkle:version 与 sparkle:shortVersionString 元素，主归档为首个 enclosure。按实际使用的 ZIP 或 DMG 验签。它只读本地清单、公钥与归档。完整发布仍需通过[人工核对](verification.md)。
