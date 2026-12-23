#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
"""从测试日志或 xcresult 统计通过、跳过、失败，不把跳过算进通过。

log 日志文件：识别 cargo test、swift test、unittest 的汇总行，打印“通过<Tab>跳过<Tab>失败”。
xcresult 结果包 清单：列出跳过的测试；有失败、没有运行任何测试，或出现清单外的跳过时返回非零。
skips 日志文件 清单 套件名：日志里每个被跳过的测试都须以“套件名/测试名”登记，否则返回非零。
"""

import json
from pathlib import Path
import re
import subprocess
import sys


def from_log(text):
    passed = skipped = failed = 0
    for p, f, i in re.findall(r"^test result: \S+ (\d+) passed; (\d+) failed; (\d+) ignored", text, re.M):
        passed, failed, skipped = passed + int(p), failed + int(f), skipped + int(i)
    # XCTest 每个测试类和总计各打一行，只取最后的总计。
    totals = re.findall(r"Executed (\d+) tests?, with (?:(\d+) tests? skipped and )?(\d+) failures?", text)
    if totals:
        count, skip, fail = (int(x or 0) for x in totals[-1])
        passed, skipped, failed = passed + count - skip - fail, skipped + skip, failed + fail
    # Swift Testing 的总数包含被跳过的测试，跳过逐条打印。
    runs = [int(n) for n in re.findall(r"Test run with (\d+) tests? in", text)]
    if any(runs):
        skip = len(re.findall(r"^➜ Test .* skipped", text, re.M))
        fail = len(re.findall(r"^✘ Test (?!run ).* failed", text, re.M))
        passed, skipped, failed = passed + sum(runs) - skip - fail, skipped + skip, failed + fail
    ran = re.findall(r"^Ran (\d+) tests? in", text, re.M)
    if ran:
        detail = dict(re.findall(r"(failures|errors|skipped)=(\d+)", text.rsplit("Ran ", 1)[-1]))
        bad = int(detail.get("failures", 0)) + int(detail.get("errors", 0))
        skip = int(detail.get("skipped", 0))
        passed, skipped, failed = passed + int(ran[-1]) - skip - bad, skipped + skip, failed + bad
    return passed, skipped, failed


def expected(path):
    rows = [line.split("\t") for line in path.read_text(encoding="utf-8").splitlines()
            if line.strip() and not line.startswith("#")]
    return {row[0]: row[1] for row in rows}


def skipped_names(text):
    """日志里被跳过的测试名：Swift Testing、XCTest、cargo test 三种写法。"""
    names = re.findall(r'^➜ Test (?:"(.+?)"|(\w+)\(.*?\)) skipped', text, re.M)
    cases = re.findall(r"^Test Case '-\[(?:\w+\.)?(\w+) (\w+)\]' skipped", text, re.M)
    ignored = re.findall(r"^test (\S+)(?: - .*?)? \.\.\. ignored", text, re.M)
    return sorted({a or b for a, b in names} | {f"{a}/{b}" for a, b in cases} | set(ignored))


def check_log_skips(log, listing, suite):
    text = log.read_text(encoding="utf-8", errors="replace")
    known, names = expected(listing), skipped_names(text)
    for name in names:
        print(f"SKIP {suite}/{name}\t{known.get(f'{suite}/{name}', '未登记的跳过')}")
    fresh = [name for name in names if f"{suite}/{name}" not in known]
    if fresh:
        sys.exit("未登记的跳过：" + "、".join(fresh))
    # 名字认不全时宁可失败，免得换了输出格式后检查失效。
    if len(names) < from_log(text)[1]:
        sys.exit(f"日志里跳过 {from_log(text)[1]} 项，只认出 {len(names)} 项的名字")


def from_xcresult(bundle, listing):
    tree = json.loads(subprocess.check_output(
        ["xcrun", "xcresulttool", "get", "test-results", "tests", "--path", str(bundle)]))
    results = {}

    def walk(node, suite):
        if node["nodeType"] == "Test Case":
            results[f"{suite}/{node['name'].removesuffix('()')}"] = node.get("result", "")
        for child in node.get("children", []):
            walk(child, node["name"] if node["nodeType"] == "Test Suite" else suite)

    for node in tree["testNodes"]:
        walk(node, "")
    known = expected(listing)
    skipped = sorted(k for k, v in results.items() if v == "Skipped")
    failed = sorted(k for k, v in results.items() if v not in {"Passed", "Skipped", "Expected Failure"})
    print(f"通过 {len(results) - len(skipped) - len(failed)}，跳过 {len(skipped)}，失败 {len(failed)}")
    for name in skipped:
        print(f"SKIP {name}\t{known.get(name, '未登记的跳过')}")
    for name in failed:
        print(f"FAIL {name}")
    if len(skipped) == len(results):
        sys.exit("没有运行任何测试")
    if failed or set(skipped) - set(known):
        sys.exit("有失败或未登记的跳过")


if __name__ == "__main__":
    if sys.argv[1] == "log":
        print(*from_log(Path(sys.argv[2]).read_text(encoding="utf-8", errors="replace")), sep="\t")
    elif sys.argv[1] == "skips":
        check_log_skips(Path(sys.argv[2]), Path(sys.argv[3]), sys.argv[4])
    else:
        from_xcresult(Path(sys.argv[2]), Path(sys.argv[3]))
