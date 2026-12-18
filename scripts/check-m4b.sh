#!/usr/bin/env bash
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
#
# M4B 验收：ffprobe、afinfo、AVFoundation 三方都要读出预期的章节数。
# 用法：scripts/check-m4b.sh <file.m4b> <章节数> [第一章标题]
set -euo pipefail

FILE="$1"; EXPECTED="$2"; FIRST_TITLE="${3:-}"
fail() { echo "FAIL: $*" >&2; exit 1; }

ffprobe -v error "$FILE" > /dev/null || fail "ffprobe 读不了"
FF_COUNT="$(ffprobe -v error -show_chapters -of json "$FILE" | python3 -I -c 'import json,sys;print(len(json.load(sys.stdin)["chapters"]))')"
[ "$FF_COUNT" = "$EXPECTED" ] || fail "ffprobe 章节数 $FF_COUNT，预期 $EXPECTED"

afinfo "$FILE" > /dev/null || fail "afinfo 读不了"

AV_OUT="$(swift -e '
import AVFoundation
let asset = AVURLAsset(url: URL(fileURLWithPath: CommandLine.arguments[1]))
let sem = DispatchSemaphore(value: 0)
Task {
    defer { sem.signal() }
    do {
        let locales = try await asset.load(.availableChapterLocales)
        let languages = locales.map { $0.identifier } + ["und"]
        let groups = try await asset.loadChapterMetadataGroups(bestMatchingPreferredLanguages: languages)
        let first = groups.first?.items.first
        let title: String = (try? await first?.load(.stringValue)) ?? nil ?? ""
        let duration = try await asset.load(.duration).seconds
        print("\(groups.count)|\(title)|\(duration)")
    } catch {
        print("0|读取失败：\(error)|0")
    }
}
sem.wait()
' "$FILE")"
AV_COUNT="${AV_OUT%%|*}"
[ "$AV_COUNT" = "$EXPECTED" ] || fail "AVFoundation 章节数 $AV_COUNT，预期 $EXPECTED（输出：$AV_OUT）"
if [ -n "$FIRST_TITLE" ]; then
  AV_TITLE="$(echo "$AV_OUT" | cut -d'|' -f2)"
  [ "$AV_TITLE" = "$FIRST_TITLE" ] || fail "AVFoundation 第一章标题“$AV_TITLE”，预期“$FIRST_TITLE”"
fi
echo "PASS: ffprobe=$FF_COUNT AVFoundation=$AV_OUT"
