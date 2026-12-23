#!/bin/bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
# 在干净检出中运行。依赖预取和联网下载工具由 CI 单独执行。
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/m7-tools.env
export CARGO_NET_OFFLINE=true CARGO_PROFILE_RELEASE_BUILD_OVERRIDE_STRIP=none
# 汇总写进 CI 的摘要页；本机运行时只打印。
summary=${GITHUB_STEP_SUMMARY:-/dev/null}

# 跑测试并把跳过数单独打出来，避免整组通过掩盖没有运行的部分。跳过的都要在清单里登记。
counted() {
    local name=$1 log code=0
    shift
    log=$(mktemp)
    "$@" 2>&1 | tee "$log" || code=$?
    printf '%s\t通过/跳过/失败\t%s\n' "$name" "$(python3 -I scripts/m7-test-summary.py log "$log")" |
        tee -a "$summary"
    python3 -I scripts/m7-test-summary.py skips "$log" scripts/m7-expected-skips.txt "$name" | tee -a "$summary" || code=1
    rm -f "$log"
    return "$code"
}

case "${1:-}" in
    tools)
        # 版本不符即失败，避免镜像升级后悄悄换了工具链。
        check() {
            [[ "$2" == *"$3"* ]] || { echo "$1 应为 $3，实际为：$2" >&2; exit 1; }
            echo "$1 $3"
        }
        [[ "$(uname -m)" == arm64 ]] || { echo '需要 Apple 芯片' >&2; exit 1; }
        check Xcode "$(xcodebuild -version | tr '\n' ' ')" "Build version $XCODE_BUILD"
        check Rust "$(rustc --version)" "rustc $RUST_VERSION "
        check XcodeGen "$(xcodegen --version)" "$XCODEGEN_VERSION"
        swift --version 2>&1 | head -2
        python3 --version
        ;;
    rust)
        shasum -a 256 -c release/fixtures.sha256
        python3 -I scripts/m3-import-fixtures.py
        shasum -a 256 -c release/fixtures.sha256
        (cd core && cargo clippy --offline --locked --workspace --all-targets --release -- -D warnings)
        # 这一项没有 AW_ACCEPTANCE 时直接返回，会被算成通过；明确排除，由验收脚本运行。
        workspace() {
            (cd core && cargo test --offline --locked --workspace --release -- --skip m2_acceptance_mobi_azw3_samples)
        }
        counted Rust workspace
        python3 -I scripts/m3-endpoint.py --self-test
        ;;
    swift)
        inference() {
            cd app/Packages/AWInference
            swift build --product aw-fake-tts-worker
            AW_FAKE_WORKER="$(swift build --show-bin-path)/aw-fake-tts-worker" swift test
        }
        counted AWInference inference
        counted 下载与存储 scripts/m7-swift-test.sh
        ;;
    bridge)
        # 只在隔离目录生成写入型产物，比较同一静态库的两次独立生成结果。
        work=$(mktemp -d)
        trap 'rm -rf "$work"' EXIT
        scripts/build-core.sh
        dir=$(cd core && cargo metadata --offline --locked --format-version 1 --no-deps |
            python3 -I -c 'import sys,json;print(json.load(sys.stdin)["target_directory"])')
        lib="$dir/aarch64-apple-darwin/release/libaw_ffi.a"
        (cd core && cargo run --offline --locked -p uniffi-bindgen -- generate --library \
            "$lib" --language swift --out-dir "$work")
        pkg=app/Packages/AWCore
        headers="$pkg/AWCoreFFI.xcframework/macos-arm64/Headers"
        cmp "$pkg/Sources/AWCore/awcore.swift" "$work/awcore.swift"
        cmp "$headers/awcoreFFI.h" "$work/awcoreFFI.h"
        cmp "$headers/module.modulemap" "$work/awcoreFFI.modulemap"
        # Rust 官方的预编译标准库自带 /Users/runner/work/rust/rust/，在托管机器上恰好位于主目录下，不算泄露。
        leaks=$(LC_ALL=C grep -aoE "$HOME/[A-Za-z0-9._/+-]*" "$lib" | grep -vE '^/Users/runner/work/rust/rust/' | sort -u || true)
        if [[ -n "$leaks" ]]; then printf '静态库里还有主目录路径：\n%s\n' "$leaks" >&2; exit 1; fi
        counted AWCore swift test --package-path "$pkg"
        ;;
    app)
        bash -n spikes/music/embed-generation.sh
        result=${AW_TEST_RESULT:-$PWD/app/.build-xc/m7-app.xcresult}
        rm -rf "$result"
        # 不受构建机上碰巧装着的工具和模型影响。
        export AW_OPTIONAL_TOOLS=off
        unset AW_MODELS_DIR AW_ACCEPTANCE AW_BENCH AW_TEST_LLM_BASE_URL AW_TEST_LLM_MODEL AW_TEST_LLM_API_KEY
        (cd app && xcodegen generate)
        # 默认全跑，只排除登记过原因的；缺条件自动跳过的也必须在清单里。
        skips=()
        while IFS=$'\t' read -r name _ kind; do
            case "$name" in ''|'#'*) continue ;; esac
            if [[ "$kind" == exclude ]]; then skips+=("-skip-testing:AudiowrightTests/$name"); fi
        done < scripts/m7-expected-skips.txt
        code=0
        (cd app && xcodebuild test -scheme Audiowright -configuration Release -skipMacroValidation \
            -onlyUsePackageVersionsFromResolvedFile -destination 'platform=macOS' -derivedDataPath .build-xc \
            -resultBundlePath "$result" ${skips[@]+"${skips[@]}"}) || code=$?
        [[ -d "$result" ]] || exit "${code:-1}"
        for name in ${skips[@]+"${skips[@]}"}; do
            echo "未运行 ${name#-skip-testing:AudiowrightTests/}" | tee -a "$summary"
        done
        python3 -I scripts/m7-test-summary.py xcresult "$result" scripts/m7-expected-skips.txt | tee -a "$summary"
        exit "$code"
        ;;
    *) echo '用法：scripts/m7-ci.sh tools|rust|swift|bridge|app' >&2; exit 2 ;;
esac
