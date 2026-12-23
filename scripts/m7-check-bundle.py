#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
"""只读检查待打包的 App：结构、许可、最低系统、动态库依赖、本机路径与用户名。

用法：m7-check-bundle.py Audiowright.app structure|distribution
"""

import base64
import binascii
import getpass
import os
from pathlib import Path
import plistlib
import re
import runpy
import subprocess
import sys
from urllib.parse import urlsplit

ROOT = Path(__file__).resolve().parents[1]
NOTICES = ROOT / "app/Audiowright/Legal/ThirdPartyNotices.txt"
PRIVATE = {".safetensors", ".gguf", ".pem", ".p12", ".key", ".awproj", ".awvoice", ".sqlite", ".xctest", ".dsym"}
MACHO = {b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe", b"\xce\xfa\xed\xfe"}
# 这些名字太普通，单独出现不代表泄露；带主目录的完整路径仍会被查出。
COMMON_NAMES = {"runner", "admin", "root", "user", "build", "builder", "test"}


def fail(message):
    sys.exit(message)


def is_macho(path):
    with path.open("rb") as handle:
        return handle.read(4) in MACHO


def check_files(app):
    for item in app.rglob("*"):
        if item.is_symlink() and (app not in item.resolve().parents or not item.exists()):
            fail("存在失效或指向包外的链接")
        if (item.suffix.lower() in PRIVATE or item.name.startswith(".env")
                or item.name in {"ffmpeg", "ffprobe", ".git"}):
            fail("包内存在模型、私有资料或非发行文件")


def check_structure(contents, xpc):
    for folder, exe in [(contents, "Audiowright"), (xpc, "InferenceService")]:
        info = plistlib.loads((folder / "Info.plist").read_bytes())
        if info.get("CFBundleExecutable") != exe or not os.access(folder / "MacOS" / exe, os.X_OK):
            fail("主程序或 XPC 缺失")
    if not os.access(xpc / "MacOS/aw-tts-worker", os.X_OK):
        fail("缺少可执行的 TTS 工作进程")
    ace = [xpc / "MacOS" / name for name in ("ace-lm", "ace-synth")]
    optional = [*ace, xpc / "MacOS/aw-sfx-worker"]
    if ace[0].exists() != ace[1].exists() or any(p.exists() and not os.access(p, os.X_OK) for p in optional):
        fail("可选生成工具缺失或不可执行")
    metal = xpc / "Resources/mlx-swift_Cmlx.bundle/Contents/Resources/default.metallib"
    if not metal.is_file() or not metal.stat().st_size:
        fail("缺少 MLX 着色器")


def check_legal(contents):
    """许可文件必须是仓库里的那份。含 Sparkle 的发行版声明多一项、编号会变，按行核对没有缺漏。"""
    resources = contents / "Resources"
    for name in ("LICENSE", "NOTICE"):
        if not (resources / name).is_file() or (resources / name).read_bytes() != (ROOT / name).read_bytes():
            fail(f"许可文件 {name} 缺失或与仓库不一致")
    path = resources / "ThirdPartyNotices.txt"
    if not path.is_file():
        fail("缺少许可文件 ThirdPartyNotices.txt")
    wanted, actual = NOTICES.read_bytes(), path.read_bytes()
    if wanted == actual:
        return
    if not (contents / "Frameworks/Sparkle.framework").is_dir():
        fail("ThirdPartyNotices.txt 与仓库不一致，请重新构建")
    text = actual.decode("utf-8", errors="replace")
    numbered = re.compile(r"  文本：|\[\d+\] -")
    have = set(text.splitlines())
    lost = [line for line in wanted.decode("utf-8").splitlines() if not numbered.match(line) and line not in have]
    refs = {n for line in re.findall(r"^  文本：(.+)$", text, re.M) for n in re.findall(r"\d+", line)}
    if lost or refs - set(re.findall(r"^\[(\d+)\] -", text, re.M)):
        fail("ThirdPartyNotices.txt 不完整")


def readable(data):
    """原始内容，加上按 UTF-16 存放的文字。逐段取出，避免把相邻的字符串连在一起。"""
    runs = re.findall(rb"(?:[\x20-\x7e]\0){4,}", data) + re.findall(rb"(?:\0[\x20-\x7e]){4,}", data)
    return data + b"\0" + b"\0".join(run.replace(b"\0", b"") for run in runs)


def check_paths(app):
    """所有文件都查，不只查可执行文件。只报文件名和次数，不回显路径内容。"""
    names = {getpass.getuser(), Path.home().name} - COMMON_NAMES
    patterns = [re.compile(rb"(?<![A-Za-z0-9])" + re.escape(n.encode()) + rb"(?![A-Za-z0-9])", re.I)
                for n in names if len(n) >= 4]
    patterns += [
        re.compile(re.escape(os.fsencode(str(Path.home())))),
        # /home/ 是构建时替换出来的固定前缀，只有 /Users/ 才是真实主目录。
        re.compile(rb"/Users/(?!Shared/)[A-Za-z0-9._-]+/"),
        # 代码里判断外置盘用的裸前缀不算，后面跟着卷名才算；临时目录同理。
        re.compile(rb"/Volumes/[A-Za-z0-9]"),
        re.compile(rb"/private/tmp/[A-Za-z0-9]"),
        re.compile(rb"/var/folders/[A-Za-z0-9_]{2}/"),
    ]
    bad = []
    for path in sorted(p for p in app.rglob("*") if p.is_file() and not p.is_symlink()):
        data = readable(path.read_bytes())
        count = sum(len(p.findall(data)) for p in patterns)
        if count:
            bad.append(f"{path.relative_to(app)}（{count} 处）")
    if bad:
        fail("包内带有本机路径或用户名，请用 scripts/m7-build.sh 重新构建：" + "、".join(bad))


def minimum(path):
    text = subprocess.run(["xcrun", "vtool", "-show-build", str(path)], capture_output=True, text=True).stdout
    values = re.findall(r"minos (\d+(?:\.\d+)*)", text)
    return max((tuple(map(int, v.split("."))) for v in values), default=None)


def check_minimum_system(app, declared):
    target = tuple(map(int, declared.split(".")))
    bad = []
    for path in sorted(p for p in app.rglob("*") if p.is_file() and not p.is_symlink() and is_macho(p)):
        value = minimum(path)
        if value and value + (0,) * (3 - len(value)) > target + (0,) * (3 - len(target)):
            bad.append(f"{path.name}（{'.'.join(map(str, value))}）")
    if bad:
        fail(f"最低系统高于声明的 {declared}：" + "、".join(bad))


def check_libraries(app):
    bad = runpy.run_path(str(ROOT / "scripts/m7-check-libs.py"))["missing"](app)
    if bad:
        fail("最低系统上找不到这些依赖，程序会一启动就退出：" + "、".join(f"{name} → {need}" for name, need in bad))


def valid_key(text):
    try:
        return len(base64.b64decode(text, validate=True)) == 32
    except (binascii.Error, ValueError):
        return False


def check_distribution(contents):
    info = plistlib.loads((contents / "Info.plist").read_bytes())
    url = urlsplit(info.get("SUFeedURL", ""))
    if (not (contents / "Frameworks/Sparkle.framework").is_dir() or url.scheme != "https"
            or not url.hostname or url.username is not None or url.password is not None):
        fail("缺少 Sparkle 或可信的更新地址")
    if not valid_key(info.get("SUPublicEDKey", "")):
        fail("缺少有效的更新公钥")
    # 界面写明只提示、不自动安装，配置必须一致。
    if info.get("SUAllowsAutomaticUpdates") is not False or info.get("SUAutomaticallyUpdate"):
        fail("更新配置允许自动安装，与界面说明不符")
    if not info.get("CFBundleShortVersionString") or not info.get("CFBundleVersion"):
        fail("缺少应用版本或构建编号")
    if "- Sparkle 2" not in (contents / "Resources/ThirdPartyNotices.txt").read_text(encoding="utf-8"):
        fail("第三方声明里没有 Sparkle")


def main():
    app, mode = Path(sys.argv[1]).resolve(), sys.argv[2]
    contents = app / "Contents"
    xpc = contents / "XPCServices/InferenceService.xpc/Contents"
    check_files(app)
    check_structure(contents, xpc)
    declared = plistlib.loads((contents / "Info.plist").read_bytes()).get("LSMinimumSystemVersion", "14.0")
    check_minimum_system(app, declared)
    check_libraries(app)
    check_legal(contents)
    check_paths(app)
    if mode == "distribution":
        check_distribution(contents)
    print("应用、XPC、工作进程、MLX 资源、许可、最低系统、动态库依赖和路径检查通过")


if __name__ == "__main__":
    main()
