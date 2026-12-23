#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
"""签名后逐个核对包内可执行文件：签名有效、硬化运行时、Team ID、时间戳和 entitlement。

用法：m7-check-signature.py Audiowright.app <Team ID，临时签名为 "not set"> <主程序的 entitlements>
"""

from pathlib import Path
import plistlib
import re
import subprocess
import sys

MACHO = {b"\xcf\xfa\xed\xfe", b"\xca\xfe\xba\xbe", b"\xce\xfa\xed\xfe"}
DOWNLOADER = {"com.apple.security.app-sandbox", "com.apple.security.network.client"}


LOCAL_WORKER = {"com.apple.security.cs.disable-library-validation": True}


def expected(name, team, wanted):
    if name == "Contents/MacOS/Audiowright":
        return wanted
    # 仅限本机验证用的临时签名，原因见 m7-sign.sh。
    worker = "InferenceService.xpc/Contents/MacOS/" in name and not name.endswith("/InferenceService")
    return LOCAL_WORKER if team == "not set" and worker else {}


def problem(name, info, actual, team, wanted):
    """info 是 codesign -dvv 的输出，actual 是实际的 entitlement。没有问题返回 None。"""
    if not re.search(r"flags=\S*\(\S*\bruntime\b", info):
        return f"{name} 没有启用硬化运行时"
    if f"TeamIdentifier={team}\n" not in info:
        return f"{name} 的 Team ID 与本次签名身份不一致"
    # 没有安全时间戳时 codesign 写的是 Signed Time=。临时签名本来就没有。
    if team != "not set" and not re.search(r"^Timestamp=", info, re.M):
        return f"{name} 没有安全时间戳"
    if "Downloader.xpc" in name:
        # Sparkle 的下载组件自带网络权限，其余都不允许。
        if set(actual) - DOWNLOADER:
            return f"{name} 带有意外的 entitlement"
    elif actual != expected(name, team, wanted):
        return f"{name} 的 entitlement 与预期不符：{sorted(actual)}"
    return None


def is_macho(path):
    with path.open("rb") as handle:
        return handle.read(4) in MACHO


def main():
    app, team, wanted = Path(sys.argv[1]), sys.argv[2], plistlib.loads(Path(sys.argv[3]).read_bytes())
    files = [p for p in sorted(app.rglob("*")) if p.is_file() and not p.is_symlink() and is_macho(p)]
    for path in files:
        name = path.relative_to(app).as_posix()
        if subprocess.run(["codesign", "--verify", "--strict", path], capture_output=True).returncode:
            sys.exit(f"{name} 签名无效")
        info = subprocess.run(["codesign", "-dvv", path], capture_output=True, text=True).stderr
        raw = subprocess.run(["codesign", "-d", "--entitlements", "-", "--xml", path], capture_output=True).stdout
        if message := problem(name, info, plistlib.loads(raw) if raw.strip() else {}, team, wanted):
            sys.exit(message)
    print(f"{len(files)} 个可执行文件的签名、硬化运行时、Team ID 和 entitlement 核对通过")


if __name__ == "__main__":
    main()
