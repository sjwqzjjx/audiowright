<!-- SPDX-License-Identifier: Apache-2.0 -->
<!-- Copyright 2026 The Audiowright Authors -->

# Changelog

[简体中文](CHANGE.md)

## Unreleased

- Add and name your own character while reviewing uncertain lines in casting.
- Casting starts as soon as you click the button once an endpoint is set, with no confirmation window; self-built versions no longer keep asking for the keychain password.
- Selecting a chapter or reopening a book no longer starts synthesis; it starts only when you ask for it.
- The interface stays responsive with a whole book in the queue, and "Cancel all" clears the list at once.
- No more stutter between sentences when listening to long chapters.
- Rendering a chapter, redoing a sentence or generating the audiobook while paused now resumes synthesis instead of leaving it queued; the queue panel shows when it is paused.
- Rename a character across the whole book from the character list in casting, or merge it into an existing one; both can be undone.
- The render queue is split into Unfinished and Done tabs, each with its total; more chapters load as you scroll, and the ones being synthesized come first.
- Removed the character library button from the studio toolbar; the library lives in the Casting tab on the right.

## 0.1.0 (build 1) — 2026-12-24

First version. It must be built from source.

- Import EPUB, MOBI, AZW3, PDF, TXT and Markdown, with automatic chapter detection and manual adjustments.
- Single-voice and multi-voice reading: detect speakers and emotions, review them, and assign voices by character.
- Local speech synthesis (Qwen3-TTS) with per-sentence caching, retakes and readback checks.
- Voice library: 399 downloadable built-in voices, voice cloning, and voice design from a description.
- Mixing with music, ambience and sound effects, with stem export.
- Export M4B with chapters or one M4A per chapter, with standard, ACX and podcast loudness presets.
