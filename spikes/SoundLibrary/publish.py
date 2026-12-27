# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
"""打包与发布。用法：
  publish.py build <App 目录>  成品转 FLAC（library/flac），生成 App 自带的 builtin-sounds.json
  publish.py upload           建三个 Release 并上传，已有且一致的跳过，可重复运行
  publish.py verify           核对 GitHub 上每个文件的大小和 SHA-256
  publish.py docs <仓库目录>   往素材仓库的本地副本写 sounds.json 和 README 里的素材一节（不提交）

已发布的素材只能新增，不能替换或删除：App 用内容摘要识别素材，换了内容旧项目就补不回来。
"""

import hashlib
import json
import subprocess
import sys
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np
import soundfile as sf

import catalog
from common import HOME, RATE

LIBRARY = HOME / "library"
FLAC = LIBRARY / "flac"
REPO = "sjwqzjjx/audiowright-voices"
TAGS = {"music": "music-v1", "ambience": "ambience-v1", "sfx": "sfx-v1"}
TITLES = {"music": "内置配乐 v1", "ambience": "内置环境声 v1", "sfx": "内置音效 v1"}
MODELS = {"music": "ACE-Step 1.5", "moss": "MOSS-SoundEffect v2.0"}
# 自动建议的事件首选哪个素材，要通用、不挑题材。
DEFAULTS = {"敲门": "轻轻敲门", "开门": "木门吱呀推开", "关门": "房门轻关", "脚步": "石板路脚步", "玻璃": "玻璃杯摔碎",
            "雨声": "屋檐夜雨", "雷声": "惊雷", "紧张": "暗流低鸣", "舒缓": "旧时光"}
BATCH = 20


def release_url(kind: str) -> str:
    return f"https://github.com/{REPO}/releases/download/{TAGS[kind]}/"


def encode(item: dict) -> dict:
    source, target = LIBRARY / "wav" / f"{item['id']}.wav", FLAC / f"{item['id']}.flac"
    samples, rate = sf.read(source, dtype="int16", always_2d=True)
    assert rate == RATE and samples.shape[1] in (1, 2), item["id"]
    if not target.exists() or target.stat().st_mtime_ns < source.stat().st_mtime_ns:
        part = target.with_suffix(".part")
        sf.write(part, samples, RATE, format="FLAC", subtype="PCM_16", compression_level=1.0)
        part.rename(target)
    packed, _ = sf.read(target, dtype="int16", always_2d=True)
    assert np.array_equal(packed, samples), item["id"]
    stereo = np.repeat(samples, 2, axis=1) if samples.shape[1] == 1 else samples
    data = target.read_bytes()
    return {**{k: item[k] for k in ("id", "kind", "group", "name", "tags")},
            "frames": len(samples), "channels": samples.shape[1], "bytes": len(data),
            "sha256": hashlib.sha256(data).hexdigest(),
            "fingerprint": hashlib.sha256((stereo.astype("<f4") / 32768).astype("<f4").tobytes()).hexdigest(),
            "model": MODELS[item.get("engine", "music" if item["kind"] == "music" else "moss")]}


def check_published(sounds: list[dict]) -> None:
    published = LIBRARY / "published.json"
    if not published.exists():
        return
    fresh = {s["id"]: s for s in sounds}
    changed = [k for k, sha in json.loads(published.read_text()).items() if fresh.get(k, {}).get("sha256") != sha]
    if changed:
        raise SystemExit(f"这些素材已经发布，不能替换或删除：{'、'.join(changed)}")


def build(app: Path) -> None:
    FLAC.mkdir(exist_ok=True)
    # 只发布检查合格的。编号不顺延，空出的编号以后可以补。
    report = json.loads((LIBRARY / "qc.json").read_text())
    items = [i for i in catalog.load() if i["id"] in report and not report[i["id"]]["problems"]]
    with ThreadPoolExecutor(6) as pool:
        sounds = list(pool.map(encode, items))
    for key in ("id", "name", "fingerprint"):
        assert len({s[key] for s in sounds}) == len(sounds), key
    target = app / "Audiowright/SoundPack/builtin-sounds.json"
    check_published(sounds)
    names = {s["name"]: s["id"] for s in sounds}
    head = {"version": 1, "releases": {k: release_url(k) for k in TAGS},
            "defaults": {event: names[name] for event, name in DEFAULTS.items() if name in names}}
    lines = ",\n".join(json.dumps(s, ensure_ascii=False, sort_keys=True) for s in sounds)
    text = json.dumps(head, ensure_ascii=False)[:-1] + f', "sounds": [\n{lines}\n]}}\n'
    json.loads(text)
    target.write_text(text)
    (LIBRARY / "builtin-sounds.json").write_text(text)
    print(len(sounds), "个", Counter(s["kind"] for s in sounds), f"{sum(s['bytes'] for s in sounds) / 1e9:.2f} GB")


def gh(*args: str) -> str:
    done = subprocess.run(["gh", *args], capture_output=True, text=True)
    if done.returncode:
        raise RuntimeError(done.stderr.strip()[-500:])
    return done.stdout


def remote(kind: str) -> dict[str, tuple[int, str]]:
    release = json.loads(gh("api", f"repos/{REPO}/releases/tags/{TAGS[kind]}"))
    pages = gh("api", "--paginate", f"repos/{REPO}/releases/{release['id']}/assets?per_page=100",
               "--jq", ".[] | [.name, .size, .digest, .state] | @tsv")
    rows = [line.split("\t") for line in pages.splitlines()]
    return {n: (int(size), digest) for n, size, digest, state in rows if state == "uploaded"}


def load() -> list[dict]:
    return json.loads((LIBRARY / "builtin-sounds.json").read_text())["sounds"]


def differences(kind: str) -> tuple[list[dict], list[str]]:
    """还没上传的，和已上传但内容不一致的。"""
    there = remote(kind)
    wanted = [s for s in load() if s["kind"] == kind]
    missing = [s for s in wanted if f"{s['id']}.flac" not in there]
    wrong = [s["id"] for s in wanted if f"{s['id']}.flac" in there
             and there[f"{s['id']}.flac"] != (s["bytes"], f"sha256:{s['sha256']}")]
    return missing, wrong


def upload() -> None:
    existing = {r["tagName"] for r in json.loads(gh("release", "list", "-R", REPO, "--json", "tagName"))}
    for kind, tag in TAGS.items():
        if tag not in existing:
            gh("release", "create", tag, "-R", REPO, "--title", TITLES[kind], "--latest=false", "--notes",
               "声剧坊内置素材，48 kHz 16 位 FLAC，CC0 1.0，由 AI 生成。在 App 的“素材库 → 内置素材”里使用，"
               "或按编号单独下载，编号见仓库里的 sounds.json。")
        missing, wrong = differences(kind)
        if wrong:
            raise SystemExit(f"{tag} 上有内容不一致的文件，先查明原因：{wrong}")
        chunks = [missing[n:n + BATCH] for n in range(0, len(missing), BATCH)]
        for n, chunk in enumerate(chunks, 1):
            gh("release", "upload", tag, "-R", REPO, *[str(FLAC / f"{s['id']}.flac") for s in chunk])
            print(tag, f"{n}/{len(chunks)}", flush=True)


def verify() -> None:
    sound = True
    for kind, tag in TAGS.items():
        missing, wrong = differences(kind)
        sound = sound and not missing and not wrong
        print(tag, "缺", len(missing), "不一致", len(wrong))
    if not sound:
        sys.exit(1)
    (LIBRARY / "published.json").write_text(json.dumps({s["id"]: s["sha256"] for s in load()}))


START, END = "<!-- 素材开始 -->", "<!-- 素材结束 -->"


def docs(checkout: Path) -> None:
    (checkout / "sounds.json").write_text((LIBRARY / "builtin-sounds.json").read_text())
    sounds = load()
    rows = []
    for kind, label in (("music", "配乐"), ("ambience", "环境声"), ("sfx", "音效")):
        groups = Counter(s["group"] for s in sounds if s["kind"] == kind)
        size = sum(s["bytes"] for s in sounds if s["kind"] == kind) / 1e6
        rows.append(f"| [{label}](../../releases/tag/{TAGS[kind]}) | {sum(groups.values())} | {size:.0f} MB | {'、'.join(groups)} |")
    section = f"""{START}
## 配乐、环境声和音效

另有 {len(sounds)} 个素材，48 kHz 16 位 FLAC，配乐多为立体声，环境声和音效为单声道。

| 类别 | 个数 | 大小 | 包含 |
| --- | --- | --- | --- |
{chr(10).join(rows)}

- 在 App 里使用：打开“素材库 → 内置素材”，试听或使用时会自动下载那一个。需要带有这一栏的 App 版本。
- 单独下载：在 [sounds.json](sounds.json) 里按名称、场景或标签查编号，再到上表对应的 Release 下载 `<编号>.flac`。

这些素材全部由 AI 按文字描述生成，不是实地录音。使用的模型是 ACE-Step 1.5（MIT）和 MOSS-SoundEffect v2.0（Apache-2.0）。同样以 [CC0 1.0](LICENSE) 公开，可以自由使用、修改和商用，不需要署名。已发布的文件不会改动，需要更换时会用新的编号。
{END}
"""
    readme = checkout / "README.md"
    text = readme.read_text()
    if START in text:
        text = text[:text.index(START)] + section + text[text.index(END) + len(END) + 1:]
    else:
        text = text.rstrip() + "\n\n" + section
    readme.write_text(text)


if __name__ == "__main__":
    command = sys.argv[1]
    if command in ("build", "docs"):
        {"build": build, "docs": docs}[command](Path(sys.argv[2]))
    else:
        {"upload": upload, "verify": verify}[command]()
