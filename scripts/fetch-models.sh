#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
#
# 按名字下载 M0 用到的模型到 ~/aw-models/<name>。
# 用法：scripts/fetch-models.sh <name>...
# 镜像：设置 HF_ENDPOINT（例如 https://hf-mirror.com）。
set -euo pipefail

MODELS_DIR="${AW_MODELS_DIR:-$HOME/aw-models}"

repo_for() {
  case "$1" in
    tts-0.6b-custom) echo "mlx-community/Qwen3-TTS-12Hz-0.6B-CustomVoice-8bit" ;;
    tts-1.7b-custom) echo "mlx-community/Qwen3-TTS-12Hz-1.7B-CustomVoice-bf16" ;;
    tts-1.7b-base)   echo "mlx-community/Qwen3-TTS-12Hz-1.7B-Base-bf16" ;;
    tts-0.6b-base)   echo "mlx-community/Qwen3-TTS-12Hz-0.6B-Base-8bit" ;;
    tts-1.7b-design) echo "mlx-community/Qwen3-TTS-12Hz-1.7B-VoiceDesign-bf16" ;;
    llm-4b)          echo "mlx-community/Qwen3-4B-Instruct-2507-4bit" ;;
    llm-1.7b)        echo "mlx-community/Qwen3-1.7B-4bit" ;;
    asr-0.6b)        echo "mlx-community/Qwen3-ASR-0.6B-bf16" ;;
    aligner)         echo "mlx-community/Qwen3-ForcedAligner-0.6B-bf16" ;;
    soulx-mlx)       echo "actnowai/SoulX-Podcast-1.7B-MLX-8bit" ;;
    soulx)           echo "Soul-AILab/SoulX-Podcast-1.7B" ;;
    vibevoice)       echo "microsoft/VibeVoice-1.5B" ;;
    moss-sfx-4bit)   echo "mlx-community/MOSS-SoundEffect-v2.0-4bit" ;;
    *) return 1 ;;
  esac
}

ALL_NAMES="tts-0.6b-custom tts-1.7b-custom tts-1.7b-base tts-0.6b-base tts-1.7b-design llm-4b llm-1.7b asr-0.6b aligner soulx-mlx soulx vibevoice moss-sfx-4bit"

usage() {
  echo "用法：$0 <name>..." >&2
  echo "可用的名字：$ALL_NAMES" >&2
}

if [ "$#" -eq 0 ]; then usage; exit 2; fi

# 先全部校验，避免下了一半才发现名字写错
for name in "$@"; do
  if ! repo_for "$name" > /dev/null; then
    echo "未知的模型名字：$name" >&2
    usage
    exit 2
  fi
done

command -v hf > /dev/null || { echo "找不到 hf 命令，请先 pip install -U huggingface_hub" >&2; exit 1; }

for name in "$@"; do
  repo="$(repo_for "$name")"
  echo "==> $name ← $repo"
  hf download "$repo" --local-dir "$MODELS_DIR/$name"
done
