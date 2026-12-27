<!-- SPDX-License-Identifier: Apache-2.0 -->
<!-- Copyright 2026 The Audiowright Authors -->

<p align="center">
  <img src="docs/images/icon.png" alt="声剧坊图标" width="128">
</p>

<h1 align="center">声剧坊 Audiowright</h1>

<p align="center">
  <a href="CHANGE.md"><img src="https://img.shields.io/badge/%E7%89%88%E6%9C%AC-v0.1.0-0a84ff" alt="版本 v0.1.0"></a>
  <img src="https://img.shields.io/badge/macOS-14%2B%20%C2%B7%20Apple%20Silicon-555?logo=apple" alt="macOS 14+ · Apple Silicon">
  <a href="LICENSE"><img src="https://img.shields.io/github/license/sjwqzjjx/audiowright?label=%E8%AE%B8%E5%8F%AF%E8%AF%81" alt="许可证"></a>
</p>

<p align="center">
  <b>简体中文</b> · <a href="README.en.md">English</a>
</p>

macOS 上的开源有声书与广播剧制作工具。导入小说，自动分章、分句，识别每句台词是谁说的，给角色配上不同的声音，在本机合成语音，最后导出带章节的 M4B 有声书。

语音合成在你的 Mac 上运行，不需要联网，也不按字数收费。多人演播的自动选角需要你自己配置一个 OpenAI 兼容接口，也可以指向本机运行的模型服务。

当前版本 v0.1.0，变更记录见 [CHANGE.md](CHANGE.md)。这是早期版本，**还没有提供安装包，需要自己从源码构建**，步骤见[安装与启动](#安装与启动)。

## 截图

<p align="center">
  <img src="docs/images/studio.png" alt="制作页" width="800">
</p>

**制作页**

- 左侧是卷和章，显示每章的合成进度；中间是逐句的正文，标出标题、旁白和对白；右侧是设置与选角。
- 每句单独合成、单独显示状态。改一句只重做一句，失败的句子可以单独重试。
- 底部播放器可以边合成边听。

<p>
  <img src="docs/images/import-chapters.png" alt="导入：确认分章" width="400">
  <img src="docs/images/import-voice.png" alt="导入：选声音与朗读方式" width="400">
</p>

**导入向导**（左：确认分章，右：选声音与朗读方式）

- 自动识别卷和章，可以合并、拆分、改名，也可以取消不想朗读的部分。内容简介等前置内容默认不读。
- 旁白声音可以先试听再选。按台词占比推荐“单人朗读”或“多人演播”。

<p align="center">
  <img src="docs/images/casting.png" alt="选角审核" width="800">
</p>

**选角审核**

- 识别出的角色和台词先给你审核，再应用到书里。把握较低的句子列为疑点，逐处确认或改选说话人，也可以新增一个自己取名的角色（例如给系统提示音用的“系统”）。
- 手动改过说话人的句子会锁定，之后重新选角不会覆盖。

<p>
  <img src="docs/images/shelf.png" alt="书架" width="430">
  <img src="docs/images/export.png" alt="导出" width="370">
</p>

**书架与导出**

- 书架显示每本书的合成进度，可以接着上次的章节继续。
- 导出时选择拆分方式、响度、采样率、声道和音质，填写封面与元数据。

## 功能

**导入**

- 支持 EPUB、MOBI、AZW3、PDF（需有文字层）、TXT 和 Markdown。
- 支持中文和英文。TXT 自动识别编码与章节标题，章节编号断档时给出提示。

**朗读方式**

- 单人朗读：全书一个声音。
- 多人演播：识别每句台词的说话人和情绪，按角色配声音。导入后不会自动开始，由你在“选角”页启动。
- 可以只选当前章，也可以暂停后续跑；不配置接口时，可以手动指定说话人。

**声音**

- Qwen3-TTS 自带的 9 个声音。
- 内置声音库：399 个声音，按语言、方言、性别、年龄和适合的角色筛选，按需下载。它们由 AI 生成，不对应任何真人，以 CC0 许可公开，可以商用，放在 [audiowright-voices](https://github.com/sjwqzjjx/audiowright-voices)。
- 录音克隆：用 5–30 秒的清晰独白制作声音，需要本人录制同意声明，或附上授权证明。
- 描述设计：用一段文字描述生成三个候选声音。
- 火山引擎云端声音（可选），见下方[已知限制](#已知限制)。

**精修**

- 改文字和朗读稿、换说话人、换声音、换一版，支持撤销与重做。
- 逐句回听：用本机语音识别检查漏读、错读。
- 已合成的句子会缓存，换章、重开都不用重做。

**配乐与音效**

- 在时间线上放配乐、环境声和音效，支持循环、淡入淡出，以及人声出现时自动压低配乐。
- 可以导入自己的素材，或使用内置的 CC0 素材。
- 可以按角色、旁白、配乐、环境声和音效导出分轨。

**导出**

- M4B：带章节标记、封面和元数据，可以整本一个文件，也可以每卷一个。
- M4A：每章一个文件。
- 响度预设：标准、ACX、播客。
- 采样率 24、44.1、48 kHz，单声道或立体声，可以同时导出 SRT 字幕。

## 系统要求

- Apple Silicon 芯片的 Mac。
- 部署目标是 macOS 14，但**目前只在 macOS 27 上完整运行过**，更早的系统没有在真机上验证。
- 内存 8 GB 起，推荐 16 GB 以上。8 GB 和 16 GB 的机型还没有做真机验收。
- 硬盘：语音模型每个约 2–3 GB，内置声音全部下载约 285 MB，另外要给合成的音频留出空间。

## 安装与启动

### 1. 准备工具

- Xcode 27.3（Swift 6.4）。Xcode 26 及更早的版本不能编译锁定的依赖。
- [Rust](https://rustup.rs) 1.95 和 [XcodeGen](https://github.com/yonaskolb/XcodeGen)：

  ```bash
  rustup target add aarch64-apple-darwin
  ```

  ```bash
  brew install xcodegen
  ```

### 2. 获取源码与依赖

```bash
git clone https://github.com/sjwqzjjx/audiowright.git
cd audiowright
scripts/setup-mlx-audio-swift.sh
mkdir -p models
```

`setup-mlx-audio-swift.sh` 会在 `~/aw-thirdparty` 下准备一份打过补丁的 [mlx-audio-swift](https://github.com/Neywa-Labs/mlx-audio-swift)。`models` 是默认的模型目录，不进 Git。

想把模型放在别处，例如外置硬盘，在 App 的“设置 → 存放位置 → 模型”里选那个目录即可。也可以在启动前用环境变量 `AW_MODELS_DIR` 指定默认目录；在设置里选过的目录优先。

### 3. 构建并启动

```bash
scripts/run-app.sh --build
```

首次构建要下载依赖，时间较长。之后没有改代码时，直接启动：

```bash
scripts/run-app.sh
```

### 4. 下载语音模型

打开“设置 › 模型”，选择模型后点“下载或继续”。开始前会显示体积和剩余空间，中断后可以续传，下载完会校验 SHA-256。连接 Hugging Face 不畅时，可以在同一页改用镜像地址。

| 模型 | 大小 | 用途 |
|---|---|---|
| Qwen3-TTS 0.6B CustomVoice | 约 2.0 GB | 自带声音，轻量，8 GB 内存选它 |
| Qwen3-TTS 1.7B CustomVoice | 约 3.1 GB | 自带声音，高质量，推荐 16 GB 以上 |
| Qwen3-TTS 0.6B / 1.7B Base | 约 2.0 / 3.1 GB | 内置声音库和克隆的声音 |
| Qwen3-TTS 1.7B VoiceDesign | 约 2.3 GB | 用描述设计声音 |
| Qwen3-ASR 0.6B | 约 0.7 GB | 逐句回听、录音转写 |
| Silero VAD、DeepFilterNet | 约 10 MB | 录音的静音检测与降噪 |

最少只需要一个 CustomVoice 模型就能开始制作。要用内置声音库，再下载一个 Base 模型。

## 制作一本书

1. 按 ⌘I 或把书拖进书架，确认分章，选好旁白声音和朗读方式，点“开始制作”。
2. 选了**单人朗读**：进入制作页后，当前章会开始合成。点“生成有声书”（⌘G）把全书排进队列。在目录里点其他章节只是切换，不会开始合成。
3. 选了**多人演播**：进入制作页后不会自动合成。
   1. 先在“设置 › 选角”填好 OpenAI 兼容接口的地址和模型。
   2. 在右侧“选角”页点“开始选角”。
   3. 审核角色和疑点，点“全部应用”，随后自动合成全书。
   
   不想选角时，点“继续渲染”或“生成有声书”，先用同一个声音合成。
4. 边听边改，需要时加配乐和音效。
5. 按 ⌘E 导出。

常用快捷键：

| 快捷键 | 作用 |
|---|---|
| ⌘I / ⌘E | 导入书稿 / 导出有声书 |
| ⌘G | 生成有声书（全书排队合成） |
| ⌘R / ⇧⌘R | 重新合成当前句 / 当前句换一版 |
| ⌘↩ | 展开或收起当前句 |
| 空格 | 播放或暂停 |
| ⌥⌘← / ⌥⌘→ | 上一句 / 下一句 |
| ⌘1 / ⌘2 / ⌘3 | 书架 / 声音库 / 素材库 |
| ⌘, | 设置 |

## 数据与隐私

书稿、项目、录音和合成的音频都保存在本机。软件不收集使用数据。只有你主动使用下面的功能时才会联网：

| 功能 | 发往哪里 | 发送什么 |
|---|---|---|
| 下载语音模型 | Hugging Face 或你填写的镜像 | 模型仓库、版本和文件名 |
| 下载内置声音 | GitHub Release，或你设置的下载地址 | 所选声音的文件名 |
| 自动选角 | 你填写的 OpenAI 兼容接口 | 所选范围的正文与已识别的角色名单 |
| 云端声音 | 你填写的火山引擎接口 | 用到云端声音的句子 |

- 点“开始选角”后，所选范围的正文会直接发往你填写的接口，不再另外确认。书名、作者、文件路径和其他书不会发送。
- 接口密钥不写进项目、日志或诊断包。火山引擎的凭据保存在系统钥匙串。
- 选角接口的 Key：自己构建的版本以明文保存在 `~/Library/Application Support/Audiowright/credentials.json`，只有当前用户可读写，因为临时签名每次构建都会变，用钥匙串会反复要求输入密码；用开发者证书签名的版本保存在钥匙串。
- 打开“只用本机”后，云端声音一律不会合成。
- 云端声音按字数计费，用之前会先显示预计费用，每本书都有花费上限。
- 只有录制参考声音和同意声明时，才需要麦克风权限。

每本书是一个 `.awproj` 项目包。项目、声音库、素材库和模型的位置都可以在“设置 › 存放位置”分别修改。自己的声音和已下载的内置声音默认保存在项目目录的 `VoiceVault` 里。

## 已知限制

- 没有经过 Apple 公证的安装包，也没有自动更新。
- 火山引擎云端合成只用录制的响应测试过，**没有连接真实的付费服务验证**，使用前请先小额试用。
- 自动选角的准确度取决于所用的模型，应用前请检查疑点。
- 扫描版 PDF 没有文字层，无法导入；带 DRM 的电子书也无法导入。
- 本机生成配乐和音效需要另外编译工具，见[生成说明](spikes/music/generation-check.md)。没有这些工具时，可以导入素材或使用素材库。

## 目录结构

```
audiowright/
├── core/                      Rust 核心（Cargo 工作区）
│   ├── aw-text/               分句、引号切分、语言检测、文本规范化
│   ├── aw-import/             读取电子书，识别卷章
│   ├── aw-project/            .awproj 项目包（SQLite）
│   ├── aw-casting/            自动选角
│   ├── aw-cloud/              OpenAI 兼容接口、火山引擎
│   ├── aw-render/             合成调度与缓存
│   ├── aw-dsp/                拼接、响度与母带处理
│   ├── aw-export/             M4B 封装
│   └── aw-ffi/                给 Swift 用的接口（UniFFI）
├── app/                       macOS App（XcodeGen）
│   ├── Audiowright/           SwiftUI 界面
│   ├── InferenceService/      推理调度服务（XPC）
│   ├── TtsWorker/             运行语音模型的独立进程（MLX）
│   ├── Packages/              Swift 包：Rust 桥接、推理调度
│   └── AudiowrightTests/      App 测试
├── scripts/                   构建、测试、打包脚本
├── release/                   发布说明与验收记录
├── third_party/patches/       第三方依赖的补丁
└── spikes/                    技术验证
```

界面、业务核心和语音模型分开运行：模型在独立进程里，崩溃时不会带着 App 一起退出。

## 开发

改了 `core/aw-ffi` 的导出接口后，要重新生成 Swift 绑定：

```bash
scripts/build-core.sh
```

运行测试：

```bash
# Rust 核心
(cd core && cargo test --workspace --release)

# 推理调度
(cd app/Packages/AWInference && swift test)

# App（先运行过 scripts/build-core.sh）
(cd app && xcodegen && xcodebuild test -scheme Audiowright -skipMacroValidation \
  -configuration Release -destination 'platform=macOS' -derivedDataPath .build-xc)
```

需要真实模型或外部服务的测试，没有配置时会自动跳过。含 MLX 的目标只能用 `xcodebuild` 构建。

约定：

- 业务逻辑放在 Rust 核心，Swift 端负责界面与系统交互。
- 代码注释、界面文字和提交信息用中文，提交格式为 `<类型>: <描述>`。
- 新文件带 SPDX 许可头。

打包、公证和发布前的检查见[发布与复验](release/README.md)。

### 版本号

版本号从 v0.1.0 开始。发新版本时同时修改：

- `app/project.yml` 的 `MARKETING_VERSION`，以及每次加 1 的 `CURRENT_PROJECT_VERSION`；
- `core/Cargo.toml` 的 `version`；
- [CHANGE.md](CHANGE.md)、[CHANGE.en.md](CHANGE.en.md)，以及两份 README 里的版本号。

## 许可证

本项目以 [Apache License 2.0](LICENSE) 发布，版权声明见 [NOTICE](NOTICE)。

第三方组件、可下载模型和可选工具有各自的许可，见[第三方声明](app/Audiowright/Legal/ThirdPartyNotices.txt)。

请只为你有权使用的文本制作有声书，也只克隆你本人或已获授权的声音。
