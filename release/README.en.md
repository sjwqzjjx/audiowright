<!-- SPDX-License-Identifier: Apache-2.0 -->
<!-- Copyright 2026 The Audiowright Authors -->

# Audiowright release checks

[中文](README.md) · [Verification matrix](verification.md) · [Anonymous results](results.tsv) · [Fixture hashes](fixtures.sha256)

Audiowright is a macOS audiobook editor for Apple silicon. The deployment target is macOS 14, but it has only been fully run on macOS 27.2 (27.0.1 has only had automated tests without models). **Older systems are unverified on real machines.** The Swift compatibility library the inference worker needs ships with macOS 26 and later only, so the app bundles its own copy, and packaging checks that every library resolves inside the bundle or exists on macOS 14. Developer ID signing, notarization, production updates, physical memory tiers and paid services are also unverified.

Building requires Xcode 27.3 (Swift 6.4.4). Tool versions are pinned in [m7-tools.env](../scripts/m7-tools.env) and checked by `scripts/m7-ci.sh tools`.

## Build and test

From the repository root, export HEAD to a fresh directory. Use `--working-tree` to include local changes and selected new source files during integration. The export excludes local docs, build products and model weights. The only spike input is the generation embedding script used by the Xcode project.

```sh
work=$(mktemp -d)
scripts/m7-clean.py "$work/source"
cd "$work/source"
export CARGO_TARGET_DIR="$work/target"
export CARGO_PROFILE_RELEASE_BUILD_OVERRIDE_STRIP=none
shasum -a 256 -c release/fixtures.sha256
scripts/m7-matrix.sh "$work/results"
```

The matrix needs cached Rust dependencies and local loopback sockets. For a new build machine with Xcode and XcodeGen, prepare public dependencies first. The following commands regenerate the bridge and project inside the isolated copy. Routine testing is local only. The GitHub workflow does not run on pushes or pull requests and can only be started manually; it has three jobs on the `xcode-27` image, without provider credentials or model downloads. On 2026-12-23 all three passed in one run (macOS 27.0.1); tests that need real models are skipped there. Skipped tests are counted separately, and every job fails on a skip not listed in [m7-expected-skips.txt](../scripts/m7-expected-skips.txt).

```sh
rustup target add aarch64-apple-darwin
(cd core && cargo fetch --locked)
scripts/setup-mlx-audio-swift.sh
scripts/m7-ci.sh rust
scripts/m7-ci.sh swift
scripts/m7-ci.sh bridge
scripts/m7-ci.sh app
```

Local tools were Xcode 27.3, Rust 1.95.0, Swift 6.4.4, Python 3.13.14, XcodeGen 2.49.1 and UniFFI 0.33.0. MLXAudio uses v0.2.2 at ea001a10 with repository patches. See [public domain texts](../core/testdata/SOURCE.md), [casting fixtures](../scripts/fixtures/casting/SOURCES.md) and [longer scenes](../scripts/fixtures/casting-long/README.md). The original Harbor text generates PDF and EPUB fixtures via `scripts/m3-import-fixtures.py`. Volc responses are replayed from `core/aw-cloud/tests/fixtures/volc`.

## Try the app

From the empty bookshelf or Settings → About, choose Journey to the West or Pride and Prejudice. Each selection creates an editable project from a short adaptation of Gutenberg 23962 or 1342. Installed macOS voices read it locally before opening. Editing and resynthesizing lines requires a local model. Press ⌘5 in a book to place sounds, preview the mix, work with a dialogue master or export stems.

In Settings → Models, select a model. If no model folder has been chosen, the app asks for one first and never defaults to the startup disk. It shows the size, volume and free space for confirmation and stops if space is short. Network errors are retried, and leaving the page does not stop the download. Eight bundled manifests cover five Qwen3 TTS variants, ASR, Silero VAD and DeepFilterNet. Weights are separate. You may also select a trusted local manifest. Choose a public HTTPS mirror and start or resume. The host receives the model and file names and revision. Downloads remain staged until file lengths, SHA-256 and the model configuration pass. Reconnect external storage and select the same manifest to resume. Existing corrupt snapshots are preserved. If a snapshot only lacks some files, just those are downloaded after confirmation. Unfinished `blobs/*.incomplete` files left by other tools keep the model from loading, and the same page explains this and can remove them. Generate manifests only from reviewed snapshots using `scripts/m7-model-manifest.py "$snapshot"` and name the bundled JSON after the model's raw ID.

## Release gates

Build with `scripts/m7-build.sh "$work/build"`, which pins dependencies and removes local paths. Then run `scripts/m7-package.sh qa "$app" "$work/qa"` for an ad-hoc signed ZIP and DMG with the hardened runtime. Packaging fails on missing or altered licenses, local paths or user names, a minimum system above the declared one, libraries that neither resolve inside the bundle nor exist on macOS 14, and unexpected entitlements. Third-party notices are in [ThirdPartyNotices.txt](../app/Audiowright/Legal/ThirdPartyNotices.txt). Optional music and effect tools are left out unless their digests are recorded in [optional-tools.json](optional-tools.json).

Generate the distribution project with `scripts/m7-release-project.py` in a dedicated checkout. Use `scripts/m7-check-media.sh "$book" 2 2 "$subtitles"` for a two-chapter stereo M4B and matching SRT, then check playback manually.

Distribution requires explicit authorization, Developer ID, notarization, a Sparkle 2 framework (re-signed by the script with your own identity), HTTPS feed, public update key and version metadata. See the [maintainer instructions](README.md) before distribution. Verify the final archive offline with `swift scripts/m7-check-update.swift "$app" "$appcast" "$archive"`. The updater stays unavailable in builds without Sparkle, and otherwise only announces new versions (`SUAllowsAutomaticUpdates` is off). Keep accounts, private signing material, user projects and raw logs out of the repository.
