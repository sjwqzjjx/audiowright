#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
"""从锁定的 Cargo 与 SwiftPM 依赖生成第三方声明。只读本机已取得的源码，不联网。

缺少任何一项的许可文本都会失败，不会悄悄漏掉。--check 只比较，不写文件。
"""

import argparse
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
LICENSES = ROOT / "release/licenses"
OUTPUT = ROOT / "app/Audiowright/Legal/ThirdPartyNotices.txt"
NAMES = re.compile(r"(LICEN[CS]E|COPYING|NOTICE|UNLICENSE|COPYRIGHT|ACKNOWLEDGMENTS)", re.I)
SOURCE_SUFFIXES = {".rs", ".swift", ".c", ".h", ".hpp", ".cpp", ".py", ".json", ".toml", ".yml"}
# 发布的 crate 包里没带许可文件，改用上游仓库同一许可的文本。
MISSING = {"dasp_": "dasp-MIT.txt", "uniffi": "MPL-2.0.txt", "whatlang": "whatlang-MIT.txt"}
ACE = "optional-acestep.txt"
MOSS = "optional-moss.txt"
SWIFT = "swift-runtime-Apache-2.0.txt"


def texts(folder, recursive=False):
    """依赖源码里的许可文件，按路径排序。"""
    paths = folder.rglob("*") if recursive else folder.iterdir()
    found = [p for p in paths if p.is_file() and NAMES.match(p.name) and p.suffix.lower() not in SOURCE_SUFFIXES]
    return [(p.relative_to(folder).as_posix(), clean(p.read_text(encoding="utf-8", errors="replace")))
            for p in sorted(found)]


def clean(text):
    return "\n".join(line.rstrip() for line in text.replace("\r\n", "\n").strip().splitlines())


def crates():
    meta = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--offline", "--locked", "--format-version", "1",
         "--filter-platform", "aarch64-apple-darwin"], cwd=ROOT / "core"))
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    seen = {i for i, p in packages.items() if p["name"] == "aw-ffi"}
    todo = list(seen)
    while todo:
        for dep in nodes[todo.pop()]["deps"]:
            # 只要会进成品的普通依赖；构建和测试依赖不分发。
            if any(k["kind"] is None for k in dep["dep_kinds"]) and dep["pkg"] not in seen:
                seen.add(dep["pkg"])
                todo.append(dep["pkg"])
    result = []
    for package in sorted((packages[i] for i in seen if packages[i]["source"]),
                          key=lambda p: (p["name"], p["version"])):
        found = texts(Path(package["manifest_path"]).parent)
        if not found:
            name = next((f for prefix, f in MISSING.items() if package["name"].startswith(prefix)), None)
            if not name:
                sys.exit(f"{package['name']} {package['version']} 没有许可文本，请补到 release/licenses 并登记")
            found = [(name, clean((LICENSES / name).read_text(encoding="utf-8")))]
        result.append((f"{package['name']} {package['version']}", package["license"] or "见许可文本",
                       f"https://crates.io/crates/{package['name']}/{package['version']}", found))
    return result


def swift_packages(checkouts, mlx_audio):
    pins = json.loads((ROOT / "app/Package.resolved").read_text())["pins"]
    result = []
    for pin in pins:
        name = pin["location"].rstrip("/").split("/")[-1].removesuffix(".git")
        folder = checkouts / name
        if not folder.is_dir():
            sys.exit(f"缺少 {name} 的源码，请先解析 Swift 依赖")
        actual = subprocess.check_output(["git", "-C", str(folder), "rev-parse", "HEAD"], text=True).strip()
        if actual != pin["state"]["revision"]:
            sys.exit(f"{name} 的源码与 app/Package.resolved 不是同一版本")
        modules = subprocess.check_output(["git", "-C", str(folder), "submodule", "status", "--recursive"], text=True)
        if any(line.startswith("-") for line in modules.splitlines()):
            sys.exit(f"{name} 的子模块没有取全，请删除后重新解析 Swift 依赖")
        found = texts(folder, recursive=True)
        license_name = "见许可文本"
        if name == "zstd":
            # zstd 为 BSD 与 GPLv2 双许可，本项目按 BSD 使用，不收录 COPYING（GPLv2）。
            found = [item for item in found if item[0] == "LICENSE"]
            license_name = "BSD-3-Clause（双许可中选用）"
        if not found:
            sys.exit(f"{name} 没有许可文本")
        result.append((f"{name} {pin['state']['version']}", license_name, pin["location"], found))
    setup = (ROOT / "scripts/setup-mlx-audio-swift.sh").read_text()
    url, tag = (re.search(rf'^{key}="([^"]+)"', setup, re.M).group(1) for key in ("URL", "TAG"))
    result.append((f"mlx-audio-swift {tag}（本项目打过补丁）", "MIT", url, texts(mlx_audio)))
    return result


def models():
    table = json.loads((ROOT / "release/model-licenses.json").read_text())["models"]
    lines = []
    for path in sorted((ROOT / "app/Audiowright/ModelManifests").glob("*.json")):
        plan = json.loads(path.read_text())
        item = table.get(plan["repository"])
        if not item:
            sys.exit(f"{plan['repository']} 没有登记许可，请补到 release/model-licenses.json")
        text = item.get("text", "Apache-2.0.txt")
        lines.append((f"{plan['repository']} @ {plan['revision'][:10]}", item["license"], item["source"],
                      [(text, clean((LICENSES / text).read_text(encoding="utf-8")))]))
    return lines


def render(sections):
    # 同一份许可文本只收录一次，条目里用编号引用；各自的版权行随文本保留。
    numbers, bodies, out = {}, [], [
        "声剧坊 Audiowright 第三方声明", "",
        "本文件由 scripts/m7-notices.py 从锁定的依赖生成，请勿手改。",
        "MPL-2.0 组件（uniffi）未经修改，源码可从条目所列地址取得。"]
    for title, note, items in sections:
        out += ["", "=" * 72, title, "=" * 72, note, ""]
        for name, license_name, source, found in items:
            refs = []
            for _, body in found:
                digest = hashlib.sha256(body.encode()).hexdigest()
                if digest not in numbers:
                    numbers[digest] = len(bodies) + 1
                    bodies.append(body)
                if numbers[digest] not in refs:
                    refs.append(numbers[digest])
            out.append(f"- {name}\n  许可：{license_name}\n  来源：{source}\n  文本：" + "、".join(f"[{n}]" for n in refs))
    out += ["", "=" * 72, "许可文本", "=" * 72]
    for number, body in enumerate(bodies, 1):
        out += ["", f"[{number}] " + "-" * 60, "", body]
    return "\n".join(out) + "\n"


def optional(name, title, source, license_name):
    return title, license_name, source, [(name, clean((LICENSES / name).read_text(encoding="utf-8")))]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--checkouts", type=Path, required=True, help="DerivedData 的 SourcePackages/checkouts")
    parser.add_argument("--mlx-audio", type=Path, required=True, help="setup-mlx-audio-swift.sh 准备的目录")
    parser.add_argument("--sparkle", type=Path, help="发行版所用 Sparkle 的 LICENSE")
    parser.add_argument("--output", type=Path, default=OUTPUT)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    std = ("Rust 标准库", "MIT OR Apache-2.0", "https://github.com/rust-lang/rust",
           [(n, clean((LICENSES / n).read_text(encoding="utf-8"))) for n in ("rust-std-MIT.txt", "Apache-2.0.txt")])
    swift = swift_packages(args.checkouts, args.mlx_audio)
    # 工作进程在 macOS 26 之前要用的 libswiftCompatibility*，随包分发。
    swift.append(("Swift 运行时兼容库（动态库）", "Apache-2.0 WITH Swift-exception", "https://github.com/swiftlang/swift",
                  [(SWIFT, clean((LICENSES / SWIFT).read_text(encoding="utf-8")))]))
    if args.sparkle:
        swift.append(("Sparkle 2", "见许可文本", "https://github.com/sparkle-project/Sparkle",
                      [("LICENSE", clean(args.sparkle.read_text(encoding="utf-8")))]))
    text = render([
        ("Rust 依赖", "静态链接进主程序。", [std, *crates()]),
        ("Swift 依赖", "除注明外，静态链接进主程序或推理工作进程。", swift),
        ("可下载的模型", "权重不在安装包内，仅在用户主动下载时取得。", models()),
        ("可选生成工具", "只有包内存在 ace-lm、ace-synth 或 aw-sfx-worker 时适用，默认发行包不含。", [
            optional(ACE, "acestep.cpp、ggml、yyjson、minimp3", "https://github.com/ServeurpersoCom/acestep.cpp", "MIT、CC0-1.0"),
            optional(MOSS, "moss-soundeffect-mlx-swift", "https://github.com/xocialize/moss-soundeffect-mlx-swift", "Apache-2.0")]),
    ])
    if args.check:
        if not args.output.is_file() or args.output.read_text(encoding="utf-8") != text:
            sys.exit("第三方声明与锁定的依赖不一致，请重新运行 scripts/m7-notices.py 后提交")
        print("第三方声明与锁定的依赖一致")
        return
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(text, encoding="utf-8")
    print(args.output)


if __name__ == "__main__":
    main()
