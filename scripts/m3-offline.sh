#!/bin/sh
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors

# 只在已有依赖上跑评测测试，不启动服务，不读模型和密钥。
set -eu
cd "$(dirname "$0")/.."
printf 'M3 seed=20261222 max_dialogue=40 context=10 git=%s\n' "$(git rev-parse --short HEAD)"
rustc --version
uname -sm
python3 - <<'PY'
from pathlib import Path
import hashlib
for root in ("core/aw-casting/src", "core/aw-import/src", "core/aw-project/src",
             "core/aw-text/src", "core/testdata/m3", "scripts/fixtures/casting",
             "scripts/fixtures/casting-long", "core/aw-casting/tests"):
    digest = hashlib.sha256()
    for p in sorted(Path(root).rglob("*")):
        if p.is_file():
            digest.update(str(p).encode() + b"\0" + hashlib.sha256(p.read_bytes()).digest())
    print(root, digest.hexdigest()[:16])
PY
python3 scripts/m3-endpoint.py --self-test
cd core
cargo test --locked --offline --release -p aw-casting --lib eval::
cargo test --locked --offline --release -p aw-casting \
  --test eval_long --test eval_import --test eval_m3 --test eval_compact --test eval_pipeline \
  -- --test-threads=1 --nocapture
cargo test --no-fail-fast --locked --offline --release -p aw-casting --test apply --test job_edits -- \
  --test-threads=1 --exact conflicting_merges_fail_in_both_orders_and_leave_review_intact \
  cyclic_merges_are_rejected changed_speaker_tag_requires_recast_before_applying \
  edit_during_request_rejects_stale_batch_and_recasts_only_that_chapter
