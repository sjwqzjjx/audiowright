#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
"""为已审核的本地 Sparkle 2 生成独立发行工程。不下载框架、不签名、不发布。"""

import argparse
import base64
import json
from pathlib import Path
import plistlib
import re
import subprocess
import tempfile
from urllib.parse import urlsplit


def generate(app, framework, feed, public_key, version, build):
    url = urlsplit(feed)
    if (url.scheme != "https" or not url.hostname or url.username is not None
            or url.password is not None or url.fragment or any(c.isspace() for c in feed)):
        raise ValueError("更新源必须是无凭据的 HTTPS 地址")
    if len(base64.b64decode(public_key, validate=True)) != 32:
        raise ValueError("无效的更新公钥")
    if not re.fullmatch(r"\d+(?:\.\d+){0,2}", version) or not re.fullmatch("[1-9][0-9]*", build):
        raise ValueError("请指定数字版本及递增的正整数构建号")
    framework = framework.resolve()
    if framework.name != "Sparkle.framework" or not (framework / "Sparkle").is_file():
        raise ValueError("请指定已审核的本地 Sparkle.framework")
    info = plistlib.loads((framework / "Resources/Info.plist").read_bytes())
    if not info.get("CFBundleShortVersionString", "").startswith("2."):
        raise ValueError("仅支持 Sparkle 2")
    # 仅为发行工程补充公钥和更新源，日常构建沿用原配置。
    spec = {
        "include": ["project.yml"],
        "name": "AudiowrightDistribution",
        "targets": {"Audiowright": {
            "dependencies": [{"framework": str(framework), "embed": True, "codeSign": False}],
            "settings": {"base": {
                "INFOPLIST_FILE": ".build-xc/Distribution.plist",
                "MARKETING_VERSION": version,
                "CURRENT_PROJECT_VERSION": build,
                "ENABLE_HARDENED_RUNTIME": True,
                "ENABLE_TESTABILITY": False,
            }},
        }},
    }
    spec_path = None
    try:
        with tempfile.NamedTemporaryFile(mode="w", dir=app, suffix=".json", delete=False) as handle:
            spec_path = Path(handle.name)
            json.dump(spec, handle)
        subprocess.run(["xcodegen", "generate", "--spec", spec_path], cwd=app, check=True)
    finally:
        if spec_path:
            spec_path.unlink(missing_ok=True)
    dest = app / ".build-xc/Distribution.plist"
    dest.parent.mkdir(exist_ok=True)
    # 默认会在首次询问时附带“自动下载并安装”，关掉后只提示，由用户决定何时安装。
    dest.write_bytes(plistlib.dumps({"SUFeedURL": feed, "SUPublicEDKey": public_key,
                                    "SUAllowsAutomaticUpdates": False,
                                    "CFBundleVersion": build, "CFBundleShortVersionString": version}))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("framework", type=Path)
    for name in ("feed", "public_key", "version", "build"):
        parser.add_argument(name)
    args = parser.parse_args()
    try:
        generate(Path(__file__).resolve().parents[1] / "app", **vars(args))
    except (OSError, ValueError, plistlib.InvalidFileException) as error:
        parser.error(str(error))
