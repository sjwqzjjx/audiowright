#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
#
# M0 ⑥ 验收：检查生成的音乐是 48 kHz 立体声，时长和目标相差 < 1 秒。
# 用法：check-music.sh <wav>:<目标秒数>...
set -euo pipefail
[ "$#" -ge 1 ] || { echo "用法：$0 <wav>:<目标秒数>..." >&2; exit 2; }
status=0
for spec in "$@"; do
  wav="${spec%:*}"; want="${spec##*:}"
  rate=$(ffprobe -v error -select_streams a:0 -show_entries stream=sample_rate -of csv=p=0 "$wav")
  channels=$(ffprobe -v error -select_streams a:0 -show_entries stream=channels -of csv=p=0 "$wav")
  dur=$(ffprobe -v error -show_entries format=duration -of csv=p=0 "$wav")
  if [ "$rate" = 48000 ] && [ "$channels" = 2 ] && python3 -I -c "import sys; sys.exit(0 if abs(float(sys.argv[1]) - float(sys.argv[2])) < 1 else 1)" "$dur" "$want"; then
    echo "PASS $wav ${rate}Hz ${channels}ch ${dur}s"
  else
    echo "FAIL $wav ${rate}Hz ${channels}ch ${dur}s（目标 ${want}s）"; status=1
  fi
done
exit $status
