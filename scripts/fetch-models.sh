#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
#
# 查找或下载 M0 用到的模型。模型只放在外置盘，绝不写进本机磁盘。
#
# 用法：
#   scripts/fetch-models.sh <name>...        缺的才下载，已有的直接复用
#   scripts/fetch-models.sh --path <name>    打印本地快照目录（不下载；没有则退出码 3）
#
# 每个名字对应一个或多个可接受的仓库（不同量化版本），按顺序找，先找到的优先；
# 都没有时下载第一个。查找范围是 AW_MODEL_CACHES（冒号分隔），下载到 HF_HUB_CACHE。
# 镜像：设置 HF_ENDPOINT（例如 https://hf-mirror.com）。
set -euo pipefail

HF_HUB_CACHE="${HF_HUB_CACHE:-/Volumes/dataspace/huggingface/cache}"
# 项目 models/hub 放开发常用模型的本地副本（scripts/localize-models.sh 复制，不进 git），优先查找
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
AW_MODEL_CACHES="${AW_MODEL_CACHES:-$ROOT/models/hub:/Volumes/dataspace/huggingface/hub:$HF_HUB_CACHE}"
export HF_HUB_CACHE

repos_for() {
  case "$1" in
    silero) echo "mlx-community/silero-vad" ;;
    deepfilter) echo "mlx-community/DeepFilterNet-mlx" ;;
    tts-0.6b-custom) echo "mlx-community/Qwen3-TTS-12Hz-0.6B-CustomVoice-8bit" ;;
    tts-1.7b-custom) echo "mlx-community/Qwen3-TTS-12Hz-1.7B-CustomVoice-8bit mlx-community/Qwen3-TTS-12Hz-1.7B-CustomVoice-bf16" ;;
    tts-0.6b-base)   echo "mlx-community/Qwen3-TTS-12Hz-0.6B-Base-8bit" ;;
    tts-1.7b-base)   echo "mlx-community/Qwen3-TTS-12Hz-1.7B-Base-8bit mlx-community/Qwen3-TTS-12Hz-1.7B-Base-bf16" ;;
    tts-1.7b-design) echo "mlx-community/Qwen3-TTS-12Hz-1.7B-VoiceDesign-4bit mlx-community/Qwen3-TTS-12Hz-1.7B-VoiceDesign-bf16" ;;
    asr-0.6b)        echo "mlx-community/Qwen3-ASR-0.6B-4bit mlx-community/Qwen3-ASR-0.6B-bf16" ;;
    aligner)         echo "mlx-community/Qwen3-ForcedAligner-0.6B-4bit mlx-community/Qwen3-ForcedAligner-0.6B-bf16" ;;
    soulx-mlx)       echo "actnowai/SoulX-Podcast-1.7B-MLX-8bit" ;;
    soulx)           echo "Soul-AILab/SoulX-Podcast-1.7B" ;;
    vibevoice)       echo "microsoft/VibeVoice-1.5B" ;;
    mosstts)         echo "OpenMOSS-Team/MOSS-TTSD-v1.0 actnowai/MOSS-TTSD-v1.0-MLX-8bit" ;;
    moss-audio-tokenizer) echo "OpenMOSS-Team/MOSS-Audio-Tokenizer" ;;
    moss-sfx-4bit)   echo "mlx-community/MOSS-SoundEffect-v2.0-4bit" ;;
    acestep-gguf)    echo "Serveurperso/ACE-Step-1.5-GGUF" ;;
    *) return 1 ;;
  esac
}

ALL_NAMES="tts-0.6b-custom tts-1.7b-custom tts-0.6b-base tts-1.7b-base tts-1.7b-design silero deepfilter asr-0.6b aligner soulx-mlx soulx vibevoice mosstts moss-audio-tokenizer moss-sfx-4bit acestep-gguf"

# 某些仓库只下载需要的文件（hf download 的 --exclude 参数）
exclude_args() {
  case "$1" in
    soulx) echo "--exclude assets/* --exclude flow.encoder.* --exclude flow.decoder.estimator.* --exclude flow.cache.pt" ;;
    *) echo "" ;;
  esac
}

usage() {
  echo "用法：$0 <name>...  |  $0 --path <name>" >&2
  echo "可用的名字：$ALL_NAMES" >&2
}

# 在各个缓存里找某个仓库最新的完整快照（含 config.json、diffusers 的 model_index.json 或 *.gguf）
find_snapshot() {
  local repo="$1" cache dir snap
  local folder="models--${repo//\//--}"
  IFS=':' read -r -a caches <<< "$AW_MODEL_CACHES"
  for cache in "${caches[@]}"; do
    dir="$cache/$folder/snapshots"
    [ -d "$dir" ] || continue
    # 还有没下完的 blob（*.incomplete）就不算完整，避免只下了 config.json 就被当成可用
    if ls "$cache/$folder/blobs/"*.incomplete > /dev/null 2>&1; then continue; fi
    for snap in $(ls -t "$dir" 2>/dev/null); do
      if [ -e "$dir/$snap/config.json" ] || [ -e "$dir/$snap/v3/config.json" ] || [ -e "$dir/$snap/model_index.json" ] || ls "$dir/$snap"/*.gguf > /dev/null 2>&1; then
        echo "$dir/$snap"
        return 0
      fi
    done
  done
  return 1
}

resolve() {
  local repo
  for repo in $(repos_for "$1"); do
    if find_snapshot "$repo"; then return 0; fi
  done
  return 1
}

check_name() {
  repos_for "$1" > /dev/null || { echo "未知的模型名字：$1" >&2; usage; exit 2; }
}

if [ "$#" -eq 0 ]; then usage; exit 2; fi

if [ "$1" = "--path" ]; then
  [ "$#" -eq 2 ] || { usage; exit 2; }
  check_name "$2"
  resolve "$2" || { echo "本地没有 $2，先运行：$0 $2" >&2; exit 3; }
  exit 0
fi

for name in "$@"; do check_name "$name"; done

case "$HF_HUB_CACHE" in
  /Volumes/*) ;;
  *) echo "拒绝下载：HF_HUB_CACHE=$HF_HUB_CACHE 不在外置盘（/Volumes/...）上" >&2; exit 4 ;;
esac
[ -d "$HF_HUB_CACHE" ] || { echo "外置盘未挂载：$HF_HUB_CACHE 不存在" >&2; exit 4; }
command -v hf > /dev/null || { echo "找不到 hf 命令，请先 pip install -U huggingface_hub" >&2; exit 1; }

for name in "$@"; do
  if path="$(resolve "$name")"; then
    echo "==> $name 已有：$path"
    continue
  fi
  repo="$(repos_for "$name" | awk '{print $1}')"
  echo "==> $name 下载 $repo → $HF_HUB_CACHE"
  # shellcheck disable=SC2046 # 故意按空格拆分成多个参数；set -f 防止 * 被 shell 展开
  set -f
  hf download "$repo" $(exclude_args "$name") > /dev/null
  set +f
  echo "==> $name 完成：$(resolve "$name")"
done
