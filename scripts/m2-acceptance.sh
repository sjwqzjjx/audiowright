#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
#
# M2 验收（设计 §8 验收、§10.4 验收追加）。只在 AW_ACCEPTANCE=1 时跑：
#   1. 评测集：OpenAI 兼容端点（AW_TEST_LLM_BASE_URL / AW_TEST_LLM_MODEL / AW_TEST_LLM_API_KEY）跑 3 遍
#      `aw-casting` 的 eval（思考档 low），合计严格口径 ≥ 90%；本机 4B、1.7B 经推理服务各跑 1 遍，只记录。
#   2. 中文《西游记》前 2 回、英文《Pride and Prejudice》前 3 章：导入 → 多人演播 → 自动选角（OpenAI 兼容）
#      → 审核全部接受 → 自动分配声音 → 全部渲染（本机 Qwen3-TTS）→ 导出 M4B；再导出 48 kHz 立体声播客预设，
#      用 ffprobe / ffmpeg ebur128 核对采样率、声道、响度（-16 LUFS ±0.5 LU，真峰值 ≤ -1 dBTP）。
#   3. 8 GB 档位：推理内存上限 4096 MB，本机 1.7B 选角 + 0.6B 渲染跑英文第 1 章；测试里每 50 ms 采样
#      服务与工作进程，合计峰值 ≤ 6 GB，LLM 与 TTS 工作进程从未同时存在。
#   4. 导入格式：自制 Markdown / MOBI / AZW3 / PDF（中英文各一）的前置 / 后置页、扫描版 PDF 与 DRM MOBI 的中文提示。
#
# 用法：AW_ACCEPTANCE=1 AW_TEST_LLM_BASE_URL=… AW_TEST_LLM_MODEL=… AW_TEST_LLM_API_KEY=… \
#         scripts/m2-acceptance.sh [--skip-core] [--only eval|import|local-eval|zh|en|8gb]…
#       scripts/m2-acceptance.sh --check-log <日志>   只按规则判定一份已有的 xcodebuild 测试日志
# 端点地址、模型名、key 只经环境变量传入，不写进任何文件。
# 模型目录：默认 models/hub，可用 AW_MODELS_DIR 指到别处（HF hub 布局）。
# 输出：AW_ACCEPTANCE_OUT（默认 /tmp/aw-m2-acceptance）下 logs/（各步日志）、export/（成品 M4B）。
# 兼容 bash 3.2。
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
MODELS="${AW_MODELS_DIR:-$ROOT/models/hub}"
OUT="${AW_ACCEPTANCE_OUT:-/tmp/aw-m2-acceptance}"
LOGS="$OUT/logs"
DERIVED="$ROOT/app/.build-xc"
EVAL_RUNS=3
EVAL_TARGET=90

# 判定一份 xcodebuild 测试日志：成功、恰好执行 1 个测试类里的测试且 0 失败、没有跳过、有指标行。
check_log() {
  local log=$1 metric=${2:-M2-METRIC}
  if [ ! -f "$log" ]; then echo "FAIL: 没有测试日志 $log" >&2; return 1; fi
  if ! grep -q "\*\* TEST EXECUTE SUCCEEDED \*\*\|\*\* TEST SUCCEEDED \*\*" "$log"; then echo "FAIL: xcodebuild 没有报成功（$log）" >&2; return 1; fi
  if grep -Eq "Test Case .* skipped|test(s)? skipped|Test skipped" "$log"; then
    echo "FAIL: 验收测试被跳过（环境变量没传到测试宿主？）（$log）" >&2; return 1
  fi
  if ! grep -Eq "Executed [1-9][0-9]* tests?, with 0 failures" "$log"; then echo "FAIL: 有失败的测试（$log）" >&2; return 1; fi
  if ! grep -q "$metric" "$log"; then echo "FAIL: 日志里没有 $metric 指标行（$log）" >&2; return 1; fi
  return 0
}

if [ "${1:-}" = "--check-log" ]; then
  [ $# -ge 2 ] || { echo "用法：$0 --check-log <日志>" >&2; exit 2; }
  check_log "$2"
  exit $?
fi

if [ "${AW_ACCEPTANCE:-}" != "1" ]; then
  echo "M2 验收只在 AW_ACCEPTANCE=1 时跑（见脚本开头的用法）" >&2
  exit 2
fi

SKIP_CORE=0
ONLY=""
while [ $# -gt 0 ]; do
  case "$1" in
    --skip-core) SKIP_CORE=1 ;;
    --only) shift; [ $# -gt 0 ] || { echo "--only 后面要跟步骤名" >&2; exit 2; }; ONLY="$ONLY $1" ;;
    *) echo "未知参数：$1" >&2; exit 2 ;;
  esac
  shift
done
wants() { [ -z "$ONLY" ] || case " $ONLY " in *" $1 "*) return 0 ;; *) return 1 ;; esac; }

if [ -z "${AW_TEST_LLM_BASE_URL:-}" ] || [ -z "${AW_TEST_LLM_MODEL:-}" ]; then
  if wants eval || wants zh || wants en; then
    echo "FAIL: 没有 AW_TEST_LLM_BASE_URL / AW_TEST_LLM_MODEL（评测与中英文整本流程要用 OpenAI 兼容端点）" >&2
    exit 1
  fi
fi
for repo in Qwen3-TTS-12Hz-0.6B-CustomVoice-8bit Qwen3-4B-Instruct-2507-4bit Qwen3-1.7B-4bit; do
  if ! ls "$MODELS/models--mlx-community--$repo"/snapshots/*/config.json >/dev/null 2>&1; then
    echo "FAIL: $MODELS 里没有 $repo，先运行 scripts/localize-models.sh 或设置 AW_MODELS_DIR" >&2
    exit 1
  fi
done

mkdir -p "$LOGS" "$OUT/export"
started=$(date +%s)
declare -a RESULTS=()
status=0
record() { RESULTS+=("$1：$2"); [ "$2" = "通过" ] || [ "$2" = "已记录" ] || status=1; }

if [ "$SKIP_CORE" -eq 0 ]; then
  echo "==> 编译 Rust 核心与 Swift 绑定"
  "$ROOT/scripts/build-core.sh" >"$LOGS/build-core.log" 2>&1 || { echo "FAIL: build-core（$LOGS/build-core.log）" >&2; exit 1; }
fi

# ---- 1. 开发端点评测集 ----
if wants eval; then
  echo "==> 评测集：OpenAI 兼容端点 × $EVAL_RUNS 遍"
  (cd "$ROOT/core" && cargo build --release -p aw-casting --example eval) >"$LOGS/eval-build.log" 2>&1
  EVAL_BIN="$(cd "$ROOT/core" && cargo metadata --format-version 1 --no-deps \
    | python3 -I -c 'import json,sys;print(json.load(sys.stdin)["target_directory"])')/release/examples/eval"
  for i in $(seq 1 "$EVAL_RUNS"); do
    "$EVAL_BIN" --engine openai --effort low --jobs 4 --verbose >"$LOGS/eval-openai-$i.log" 2>&1 || true
    grep -E "：严格|^总计" "$LOGS/eval-openai-$i.log" | sed "s/^/  第 $i 遍 /"
  done
  # 合计：把每遍的 “zh：严格 h/t” 与 “en：严格 h/t” 加起来
  summary=$(cat "$LOGS"/eval-openai-[0-9]*.log | python3 -I -c '
import re, sys
tot = {}
for line in sys.stdin:
    m = re.match(r"\s*(\w+)：严格 (\d+)/(\d+) = [\d.]+%，参考 (\d+)/(\d+)", line)
    if m:
        lang = m.group(1); h, t, v = int(m.group(2)), int(m.group(3)), int(m.group(4))
        a = tot.setdefault(lang, [0, 0, 0]); a[0] += h; a[1] += t; a[2] += v
H = sum(a[0] for a in tot.values()); T = sum(a[1] for a in tot.values()); V = sum(a[2] for a in tot.values())
parts = ["%s 严格 %d/%d = %.1f%%" % (k, a[0], a[1], 100.0 * a[0] / max(a[1], 1)) for k, a in sorted(tot.items())]
print("%.1f|合计严格 %d/%d = %.1f%%，参考 %d/%d = %.1f%%；%s" % (100.0 * H / max(T, 1), H, T, 100.0 * H / max(T, 1), V, T, 100.0 * V / max(T, 1), "，".join(parts)))
')
  pct=${summary%%|*}
  echo "  ${summary#*|}"
  if python3 -I -c "import sys; sys.exit(0 if float('$pct') >= $EVAL_TARGET else 1)"; then
    record "评测集（开发端点 ≥ ${EVAL_TARGET}%）" "通过"
  else
    record "评测集（开发端点 ≥ ${EVAL_TARGET}%）" "失败（${summary#*|}）"
  fi
fi

# ---- 4（Rust 部分）. 生成 MOBI / AZW3 / DRM 样本并在核心层检查 ----
if wants import; then
  echo "==> 导入格式：Rust 生成 MOBI / AZW3 样本"
  if (cd "$ROOT/core" && AW_ACCEPTANCE=1 AW_ACCEPTANCE_OUT="$OUT" cargo test --release -p aw-import --test m2_acceptance -- --nocapture) \
      >"$LOGS/import-rust.log" 2>&1; then
    grep "M2-IMPORT" "$LOGS/import-rust.log" | sed 's/^/  /'
  else
    record "导入格式（Rust）" "失败（$LOGS/import-rust.log）"
  fi
fi

# ---- App 测试 ----
(cd "$ROOT/app" && xcodegen generate --quiet)
echo "==> 编译 App 与测试"
xcodebuild build-for-testing -project "$ROOT/app/Audiowright.xcodeproj" -scheme Audiowright \
  -skipMacroValidation -configuration Release -destination 'platform=macOS' \
  -derivedDataPath "$DERIVED" >"$LOGS/build-for-testing.log" 2>&1 \
  || { echo "FAIL: 编译 App 测试（$LOGS/build-for-testing.log）" >&2; exit 1; }

# 跑一个测试；TEST_RUNNER_ 前缀由 xcodebuild 去掉后传给测试宿主
run_test() {
  local name=$1 slug=$2 only=$3 log="$LOGS/$2.log"
  echo "==> $name（$only）"
  TEST_RUNNER_AW_ACCEPTANCE=1 TEST_RUNNER_AW_MODELS_DIR="$MODELS" TEST_RUNNER_AW_ACCEPTANCE_OUT="$OUT" \
  TEST_RUNNER_AW_TEST_LLM_BASE_URL="${AW_TEST_LLM_BASE_URL:-}" TEST_RUNNER_AW_TEST_LLM_MODEL="${AW_TEST_LLM_MODEL:-}" \
  TEST_RUNNER_AW_TEST_LLM_API_KEY="${AW_TEST_LLM_API_KEY:-}" \
  xcodebuild test-without-building -project "$ROOT/app/Audiowright.xcodeproj" -scheme Audiowright \
    -configuration Release -destination 'platform=macOS' -derivedDataPath "$DERIVED" \
    -only-testing:"AudiowrightTests/$only" >"$log" 2>&1 || true
  grep -E "M2-(METRIC|INFO|CAST|EMOTION|INSTRUCT|EXPORT|EVAL|IMPORT)" "$log" | sed 's/^/  /' || true
  grep -E ": error: |failed \(" "$log" | grep -Ev "^Test Suite|DVTPlugIn|\[Connection\]" | head -20 | sed 's/^/  ! /' || true
  if check_log "$log"; then record "$name" "通过"; else record "$name" "失败（$log）"; fi
}

# 核对 48 kHz 立体声播客成品：采样率、声道、积分响度、真峰值
check_podcast() {
  local tag=$1 file
  file=$(ls "$OUT/export/$tag-podcast-48k-stereo"/*.m4b 2>/dev/null | head -n 1 || true)
  if [ -z "$file" ]; then record "$tag 48k 立体声播客成品" "失败（找不到 M4B）"; return; fi
  local rate ch loud
  rate=$(ffprobe -v error -select_streams a:0 -show_entries stream=sample_rate -of csv=p=0 "$file")
  ch=$(ffprobe -v error -select_streams a:0 -show_entries stream=channels -of csv=p=0 "$file")
  loud=$(ffmpeg -hide_banner -nostats -i "$file" -af ebur128=peak=true -f null - 2>&1 | python3 -I -c '
import re, sys
t = sys.stdin.read().split("Summary:")[-1]
i = re.search(r"I:\s+(-?[\d.]+) LUFS", t); p = re.search(r"Peak:\s+(-?[\d.]+|-inf) dBFS", t); lra = re.search(r"LRA:\s+(-?[\d.]+) LU", t)
print("%s %s %s" % (i.group(1) if i else "nan", p.group(1) if p else "nan", lra.group(1) if lra else "nan"))
')
  read -r li tp lra <<<"$loud"
  echo "  $tag 播客 48k 立体声：${rate} Hz，${ch} 声道，积分响度 ${li} LUFS，真峰值 ${tp} dBTP，LRA ${lra} LU（$file）"
  if [ "$rate" = "48000" ] && [ "$ch" = "2" ] && python3 -I -c "import sys; sys.exit(0 if abs(float('$li') + 16) <= 0.5 and float('$tp') <= -1.0 else 1)"; then
    record "$tag 48k 立体声播客成品" "通过"
  else
    record "$tag 48k 立体声播客成品" "失败（${rate} Hz / ${ch} 声道 / ${li} LUFS / ${tp} dBTP）"
  fi
}

if wants import; then run_test "导入格式（App）" import-app "M2ImportAcceptanceTests"; fi
if wants local-eval; then
  run_test "评测集（本机 4B、1.7B，只记录）" local-eval "M2AcceptanceTests/testLocalModelsCastingEval"
fi
if wants zh; then
  run_test "中文整本（西游记前 2 回）" book-zh "M2AcceptanceTests/testChineseBookMultiVoice"
  check_podcast zh
fi
if wants en; then
  run_test "英文整本（Pride and Prejudice 前 3 章）" book-en "M2AcceptanceTests/testEnglishBookMultiVoice"
  check_podcast en
fi
if wants 8gb; then run_test "8 GB 档位（英文第 1 章）" tier-8gb "M2AcceptanceTests/testEightGigabyteTierEnglishChapterOne"; fi

ended=$(date +%s)
echo "== M2 验收 =="
if [ ${#RESULTS[@]} -gt 0 ]; then for r in "${RESULTS[@]}"; do echo "  $r"; done; fi
echo "总用时 $(( (ended - started) / 60 )) 分 $(( (ended - started) % 60 )) 秒；日志 $LOGS；成品 $OUT/export"
if [ "$status" -eq 0 ]; then echo "M2 验收：通过"; else echo "M2 验收：有未通过的项"; fi
exit "$status"
