<!-- SPDX-License-Identifier: Apache-2.0 -->
<!-- Copyright 2026 The Audiowright Authors -->

<p align="center">
  <img src="docs/images/icon.png" alt="Audiowright icon" width="128">
</p>

<h1 align="center">Audiowright (声剧坊)</h1>

<p align="center">
  <a href="CHANGE.en.md"><img src="https://img.shields.io/badge/version-v0.1.0-0a84ff" alt="Version v0.1.0"></a>
  <img src="https://img.shields.io/badge/macOS-14%2B%20%C2%B7%20Apple%20Silicon-555?logo=apple" alt="macOS 14+ · Apple Silicon">
  <a href="LICENSE"><img src="https://img.shields.io/github/license/sjwqzjjx/audiowright?label=license" alt="License"></a>
</p>

<p align="center">
  <a href="README.md">简体中文</a> · <b>English</b>
</p>

An open-source audiobook and audio drama maker for macOS. Import a novel, and Audiowright splits it into chapters and sentences, works out who speaks each line, gives each character a voice, synthesizes speech on your Mac, and exports an M4B audiobook with chapters.

Speech synthesis runs locally, with no network connection and no per-character fees. Automatic casting for multi-voice books needs an OpenAI-compatible endpoint that you configure. It can be a model server running on your own Mac.

The current version is v0.1.0; see [CHANGE.en.md](CHANGE.en.md). This is an early release. **There is no installer yet, so you need to build from source** as described in [Install and run](#install-and-run). The interface is in Chinese only.

## Screenshots

<p align="center">
  <img src="docs/images/studio.png" alt="Studio" width="800">
</p>

**Studio**

- Volumes and chapters with progress on the left, the text sentence by sentence in the middle, settings and casting on the right.
- Each sentence is synthesized separately. Editing one sentence only redoes that sentence, and failed sentences can be retried individually.
- You can listen while the rest of the book is still being synthesized.

<p>
  <img src="docs/images/import-chapters.png" alt="Import: confirm chapters" width="400">
  <img src="docs/images/import-voice.png" alt="Import: voice and reading mode" width="400">
</p>

**Import wizard** (left: chapters, right: voice and reading mode)

- Volumes and chapters are detected automatically. You can merge, split and rename them, or skip parts you don't want read. Front matter such as a synopsis is skipped by default.
- Preview narrator voices before choosing one. The wizard suggests single-voice or multi-voice reading based on how much dialogue the book has.

<p align="center">
  <img src="docs/images/casting.png" alt="Casting review" width="800">
</p>

**Casting review**

- You review the detected characters and lines before they are applied. Low-confidence lines are listed so you can confirm or change the speaker, or add a character of your own, such as "System" for on-screen messages.
- Lines whose speaker you set by hand are locked and never overwritten by later casting runs.

<p>
  <img src="docs/images/shelf.png" alt="Shelf" width="430">
  <img src="docs/images/export.png" alt="Export" width="370">
</p>

**Shelf and export**

- The shelf shows progress for every book and lets you continue where you left off.
- Export options cover file splitting, loudness, sample rate, channels, quality, cover art and metadata.

## Features

**Import**

- EPUB, MOBI, AZW3, PDF (with a text layer), TXT and Markdown.
- Chinese and English books. For TXT files, the encoding and chapter headings are detected, and gaps in chapter numbering are reported.

**Reading modes**

- Single voice: one voice for the whole book.
- Multi-voice: detects the speaker and emotion of each line and assigns voices by character. It never starts by itself after import; you start it from the casting tab.
- Cast only the current chapter, or pause and resume. Without an endpoint you can still assign speakers by hand.

**Voices**

- 9 voices that come with Qwen3-TTS.
- A built-in library of 399 voices, filtered by language, dialect, gender, age and role, downloaded on demand. They are AI-generated, do not represent any real person, and are published under CC0 in [audiowright-voices](https://github.com/sjwqzjjx/audiowright-voices), including for commercial use.
- Voice cloning from 5–30 seconds of clear speech. It requires a recorded consent statement from the speaker or proof of your authorization.
- Voice design: describe a voice and get three candidates.
- Optional Volcengine cloud voices; see [Known limitations](#known-limitations).

**Editing**

- Edit the text or its spoken form, change the speaker or voice, or generate another take, with undo and redo.
- Readback check: local speech recognition finds skipped or misread words.
- Finished sentences are cached, so nothing is redone when you switch chapters or reopen a book.

**Music and sound effects**

- Place music, ambience and effects on a timeline, with looping, fades, and automatic ducking under speech.
- Import your own files or use the bundled CC0 sounds.
- Export stems by character, narrator, music, ambience and effects.

**Export**

- M4B with chapter markers, cover art and metadata, as one file per book or per volume.
- M4A, one file per chapter.
- Loudness presets: standard, ACX and podcast.
- 24, 44.1 or 48 kHz, mono or stereo, with optional SRT subtitles.

## Requirements

- A Mac with Apple Silicon.
- The deployment target is macOS 14, but the app **has only been fully run on macOS 27**. Earlier versions have not been verified on real machines.
- 8 GB of memory at minimum, 16 GB or more recommended. Machines with 8 GB and 16 GB have not gone through acceptance testing.
- Disk space: about 2–3 GB per speech model and about 285 MB for all built-in voices, plus room for synthesized audio.

## Install and run

### 1. Tools

- Xcode 27.3 (Swift 6.4). Xcode 26 and earlier cannot build the pinned dependencies.
- [Rust](https://rustup.rs) 1.95 and [XcodeGen](https://github.com/yonaskolb/XcodeGen):

  ```bash
  rustup target add aarch64-apple-darwin
  ```

  ```bash
  brew install xcodegen
  ```

### 2. Source and dependencies

```bash
git clone https://github.com/sjwqzjjx/audiowright.git
cd audiowright
scripts/setup-mlx-audio-swift.sh
mkdir -p models
```

`setup-mlx-audio-swift.sh` prepares a patched copy of [mlx-audio-swift](https://github.com/Neywa-Labs/mlx-audio-swift) in `~/aw-thirdparty`. `models` is the default model folder and is ignored by Git.

To keep models elsewhere, such as on an external drive, choose that folder in the app under Settings → Storage → Models (设置 → 存放位置 → 模型). You can also set the `AW_MODELS_DIR` environment variable before launching to change the default folder; a folder chosen in Settings takes precedence.

### 3. Build and launch

```bash
scripts/run-app.sh --build
```

The first build downloads dependencies and takes a while. If the code hasn't changed, launch directly:

```bash
scripts/run-app.sh
```

### 4. Download speech models

Open Settings › Models (设置 › 模型), choose a model and start the download. The size and free space are shown first, interrupted downloads can be resumed, and files are verified with SHA-256. You can enter a mirror address on the same page if Hugging Face is hard to reach.

| Model | Size | Used for |
|---|---|---|
| Qwen3-TTS 0.6B CustomVoice | about 2.0 GB | Bundled voices; lightweight, for 8 GB machines |
| Qwen3-TTS 1.7B CustomVoice | about 3.1 GB | Bundled voices; higher quality, 16 GB or more recommended |
| Qwen3-TTS 0.6B / 1.7B Base | about 2.0 / 3.1 GB | Built-in voice library and cloned voices |
| Qwen3-TTS 1.7B VoiceDesign | about 2.3 GB | Designing voices from a description |
| Qwen3-ASR 0.6B | about 0.7 GB | Readback check and transcription |
| Silero VAD, DeepFilterNet | about 10 MB | Silence detection and noise reduction for recordings |

One CustomVoice model is enough to get started. Add a Base model to use the built-in voice library.

## Making a book

1. Press ⌘I or drop a book onto the shelf. Confirm the chapters, choose a narrator and a reading mode, and start.
2. **Single voice:** the current chapter starts rendering when the studio opens. Press ⌘G to queue the whole book. Clicking another chapter only opens it and never starts rendering.
3. **Multi-voice:** nothing is rendered automatically.
   1. Enter the address and model of an OpenAI-compatible endpoint in Settings › Casting (设置 › 选角).
   2. Start casting (开始选角) from the casting tab.
   3. Review the characters and uncertain lines, then apply. The whole book is then rendered.

   To skip casting, continue rendering (继续渲染) or press ⌘G to use one voice for now.
4. Listen, edit, and add music or effects if you like.
5. Press ⌘E to export.

| Shortcut | Action |
|---|---|
| ⌘I / ⌘E | Import a book / export the audiobook |
| ⌘G | Render the whole book |
| ⌘R / ⇧⌘R | Re-render the current sentence / generate another take |
| ⌘↩ | Expand or collapse the current sentence |
| Space | Play or pause |
| ⌥⌘← / ⌥⌘→ | Previous / next sentence |
| ⌘1 / ⌘2 / ⌘3 | Shelf / voices / sounds |
| ⌘, | Settings |

## Data and privacy

Books, projects, recordings and synthesized audio stay on your Mac. The app does not collect usage data. It only goes online when you use one of these features:

| Feature | Destination | What is sent |
|---|---|---|
| Downloading speech models | Hugging Face or a mirror you enter | Model repository, revision and file names |
| Downloading built-in voices | GitHub Releases or an address you set | File names of the chosen voices |
| Automatic casting | The OpenAI-compatible endpoint you enter | Text in the chosen range and the characters found so far |
| Cloud voices | The Volcengine endpoint you enter | Sentences that use a cloud voice |

- When you start casting, the text in the chosen range is sent straight to the endpoint you entered, without a separate confirmation. The title, author, file path and your other books are not sent.
- API keys are never written to projects, logs or diagnostic packages. Volcengine credentials are stored in the system keychain.
- The casting endpoint key is stored in plain text in `~/Library/Application Support/Audiowright/credentials.json`, readable only by your user account, when you build the app yourself. Ad-hoc signatures change with every build, so the keychain would keep asking for your password. Builds signed with a developer certificate store it in the keychain.
- With "local only" (只用本机) turned on, cloud voices are never synthesized.
- Cloud voices are billed by character. An estimate is shown first, and every book has a spending limit.
- The microphone is only used to record reference voices and consent statements.

Each book is an `.awproj` project package. You can change the folders for projects, voices, sounds and models separately in Settings › Storage (设置 › 存放位置). By default, your own voices and downloaded built-in voices are stored in `VoiceVault` inside the projects folder.

## Known limitations

- There is no notarized installer and no automatic update.
- Volcengine synthesis has only been tested against recorded responses and **has not been verified against the real paid service**. Try it with a small amount first.
- Casting accuracy depends on the model you use. Check the uncertain lines before applying.
- Scanned PDFs without a text layer and DRM-protected e-books cannot be imported.
- Generating music and effects locally requires tools you compile separately; see [the notes](spikes/music/generation-check.md) (Chinese). Without them, import your own files or use the sound library.

## Project layout

```
audiowright/
├── core/                      Rust core (Cargo workspace)
│   ├── aw-text/               Sentences, quotes, language detection, normalization
│   ├── aw-import/             E-book reading and chapter detection
│   ├── aw-project/            .awproj project packages (SQLite)
│   ├── aw-casting/            Automatic casting
│   ├── aw-cloud/              OpenAI-compatible endpoints, Volcengine
│   ├── aw-render/             Render scheduling and caching
│   ├── aw-dsp/                Assembly, loudness and mastering
│   ├── aw-export/             M4B packaging
│   └── aw-ffi/                Interface for Swift (UniFFI)
├── app/                       macOS app (XcodeGen)
│   ├── Audiowright/           SwiftUI interface
│   ├── InferenceService/      Inference scheduler (XPC)
│   ├── TtsWorker/             Separate process that runs speech models (MLX)
│   ├── Packages/              Swift packages: Rust bridge, inference scheduling
│   └── AudiowrightTests/      App tests
├── scripts/                   Build, test and packaging scripts
├── release/                   Release notes and acceptance records
├── third_party/patches/       Patches for third-party dependencies
└── spikes/                    Technical experiments
```

Speech models run in their own process, so a crash there does not take the app down.

## Development

After changing the interface exported by `core/aw-ffi`, regenerate the Swift bindings:

```bash
scripts/build-core.sh
```

Run the tests:

```bash
# Rust core
(cd core && cargo test --workspace --release)

# Inference scheduling
(cd app/Packages/AWInference && swift test)

# App (run scripts/build-core.sh first)
(cd app && xcodegen && xcodebuild test -scheme Audiowright -skipMacroValidation \
  -configuration Release -destination 'platform=macOS' -derivedDataPath .build-xc)
```

Tests that need real models or external services are skipped when those are not configured. Targets that use MLX can only be built with `xcodebuild`.

Conventions:

- Business logic belongs in the Rust core; Swift handles the interface and system integration.
- Comments, interface text and commit messages are in Chinese. Commits use the form `<type>: <description>`.
- New files carry an SPDX license header.

For packaging, notarization and release checks, see [release checks](release/README.en.md).

### Version numbers

Versions start at v0.1.0. For a new release, update all of these together:

- `MARKETING_VERSION` in `app/project.yml`, plus `CURRENT_PROJECT_VERSION`, which goes up by 1 each time;
- `version` in `core/Cargo.toml`;
- [CHANGE.md](CHANGE.md), [CHANGE.en.md](CHANGE.en.md), and the version shown in both READMEs.

## License

Audiowright is released under the [Apache License 2.0](LICENSE). See [NOTICE](NOTICE) for the copyright notice.

Third-party components, downloadable models and optional tools have their own licenses; see the [third-party notices](app/Audiowright/Legal/ThirdPartyNotices.txt).

Only make audiobooks from text you have the right to use, and only clone your own voice or voices you are authorized to use.
