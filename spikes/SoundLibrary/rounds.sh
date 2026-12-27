#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
# 生成清单里还没有的素材，检查，不合格的换种子重做，最多 3 轮；最后从试过的里面挑最好的。可中断后重跑。
set -euo pipefail
cd "$(dirname "$0")"
HOME_DIR="${AW_SOUNDS_DIR:-/Volumes/dataspace/aw-sounds}"
PY="$HOME_DIR/venv/bin/python"
make_missing() {
  "$PY" -u make.py music catalog.json "$HOME_DIR/library"
  "$PY" -u make.py moss catalog.json "$HOME_DIR/library"
}
make_missing
for round in 1 2 3; do
  echo "== 第 $round 轮"
  "$PY" qc.py check
  "$PY" qc.py retry
  make_missing
done
"$PY" qc.py check
"$PY" qc.py settle
"$PY" qc.py check
