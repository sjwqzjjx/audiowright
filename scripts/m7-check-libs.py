#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
"""检查包内每个可执行文件和动态库的强依赖，在最低系统上是否都找得到。

不看本机有没有：开发机系统较新，/usr/lib/swift 里会有旧系统没有的库。
系统依赖须列在 release/macos14-system-libraries.txt，其余必须能按 dyld 的规则在包内解析。
用法：m7-check-libs.py Audiowright.app
"""

from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
SYSTEM_LIST = ROOT / "release/macos14-system-libraries.txt"
MACHO = {b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe", b"\xce\xfa\xed\xfe"}


def is_macho(path):
    with path.open("rb") as handle:
        return handle.read(4) in MACHO


def otool(option, path):
    return subprocess.check_output(["xcrun", "otool", "-arch", "arm64", option, str(path)], text=True)


class Image:
    """一个 Mach-O：类型、强依赖和 rpath。"""

    def __init__(self, path):
        self.path = path
        self.executable = re.search(r"\bEXECUTE\b", otool("-hv", path)) is not None
        own = otool("-D", path).splitlines()[1:]
        lines = otool("-L", path).splitlines()[1:]
        found = [re.fullmatch(r"\s+(.+?) \(compatibility version .*?\)", line) for line in lines]
        self.needs = [m[1] for m in found if m and not m[0].endswith(", weak)") and m[1] not in own]
        self.rpaths = re.findall(r"cmd LC_RPATH\n.*\n\s+path (.+) \(offset \d+\)", otool("-l", path))


def system_names():
    lines = SYSTEM_LIST.read_text(encoding="utf-8").splitlines()
    return {line for line in lines if line and not line.startswith("#")}


def in_old_system(path, names):
    if match := re.fullmatch(r"/usr/lib/((?:swift/)?[^/]+)\.dylib", path):
        return match[1] in names
    if match := re.match(r"/System/Library/Frameworks/([^/]+\.framework)/", path):
        return match[1] in names
    return False


def expand(path, image, main):
    return (path.replace("@executable_path", str(main.parent), 1).replace("@loader_path", str(image.parent), 1)
            if path.startswith("@") else path)


def missing(app):
    """返回 [(文件, 找不到的依赖)]。"""
    app = app.resolve()
    names = system_names()
    images = {p: Image(p) for p in sorted(app.rglob("*")) if p.is_file() and not p.is_symlink() and is_macho(p)}
    bad = set()

    def locate(need, image, main, rpaths):
        choices = [f"{base}{need[len('@rpath'):]}" for base in rpaths] if need.startswith("@rpath/") else [
            expand(need, image.path, main)]
        for choice in choices:
            if in_old_system(choice, names):
                return True
            target = Path(choice).resolve()
            if app in target.parents and target in images:
                return target
        return None

    def walk(image, main, inherited, seen):
        # dyld 会沿加载链累积 rpath：先是自己的，再是加载者的。
        rpaths = [expand(p, image.path, main) for p in image.rpaths] + inherited
        for need in image.needs:
            target = locate(need, image, main, rpaths)
            if target is None:
                bad.add((image.path.relative_to(app).as_posix(), need))
            elif target is not True and target not in seen:
                seen.add(target)
                walk(images[target], main, rpaths, seen)

    reached = set()
    for path, image in images.items():
        if image.executable:
            seen = {path}
            walk(image, path, [], seen)
            reached |= seen
    # 没有被任何程序直接链接的库（插件）也要自洽，按主程序的位置解析。
    for path in images.keys() - reached:
        walk(images[path], app / "Contents/MacOS/Audiowright", [], {path})
    return sorted(bad)


def main():
    bad = missing(Path(sys.argv[1]))
    if bad:
        sys.exit("最低系统上找不到这些依赖，程序会一启动就退出：" + "、".join(f"{name} → {need}" for name, need in bad))
    print("所有动态库依赖都能在包内或最低系统中找到")


if __name__ == "__main__":
    main()
