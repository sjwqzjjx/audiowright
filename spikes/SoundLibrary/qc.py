# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
"""检查成品并安排重做。用法：
  qc.py check          检查 library/wav，结果写 library/qc.json，列出不合格的
  qc.py refinish       从原始音频重新裁剪有问题的配乐
  qc.py retry          不合格的移到 library/tried，换种子编号，再跑 make.py 即可重做
  qc.py reword         改写过不合格素材的描述后运行：全部移走，按新描述从头再试 MAX_TAKES 次
  qc.py settle         多次重做仍不合格的，从试过的里面挑分数最高的放回

环境和音效的相符度下限按用户试听通过的 20 个样本（最低 0.25）留余量定。配乐的相符度与听感不对应，
只查技术问题和有没有人声。
"""

import json
import shutil
import sys

import numpy as np
import soundfile as sf

import catalog
from common import HOME, RATE, finish

LIBRARY = HOME / "library"
WAV, RAW, TRIED = LIBRARY / "wav", LIBRARY / "raw", LIBRARY / "tried"
REPORT, TAKES, VECTORS = LIBRARY / "qc.json", LIBRARY / "takes.json", LIBRARY / "vectors.npz"
MATCH = 0.22
MATCH_RANKED = 0.30
TOP = 0.10
TWIN = 0.97
CLIPPED = 0.001
MAX_TAKES = 4
# 每改一次描述，次数从下一个整百重新开始，种子也就不同。
WORDING = 100
FRAME = RATE // 20
SINGING = ["a person singing a song with lyrics", "human vocals singing"]
INSTRUMENTAL = ["instrumental music without vocals", "background music played by instruments"]


def read(path, default):
    return json.loads(path.read_text()) if path.exists() else default


def write(path, value) -> None:
    part = path.with_suffix(".part")
    part.write_text(json.dumps(value, ensure_ascii=False, indent=1))
    part.rename(path)


def frames_db(x: np.ndarray) -> np.ndarray:
    mono = x.mean(axis=1)
    mono = np.pad(mono, (0, max(0, FRAME - len(mono))))
    blocks = mono[:len(mono) // FRAME * FRAME].reshape(-1, FRAME)
    return 20 * np.log10(np.sqrt((blocks ** 2).mean(axis=1)) + 1e-9)


def longest(mask: np.ndarray) -> float:
    """最长连续为真的秒数。"""
    best = run = 0
    for value in mask:
        run = run + 1 if value else 0
        best = max(best, run)
    return best * FRAME / RATE


def technical(item: dict, x: np.ndarray, raw: np.ndarray) -> list[str]:
    kind, seconds, wanted = item["kind"], len(x) / RATE, item["seconds"]
    level = frames_db(x)
    problems = []
    if not np.isfinite(x).all() or np.abs(x).max() < 10 ** (-30 / 20):
        problems.append("几乎无声")
    if (np.abs(raw) > 0.999).mean() > CLIPPED:
        problems.append("原始音频爆音")
    short = {"music": 0.5, "ambience": 0.9, "sfx": 0.2}[kind]
    if seconds < max(0.15, wanted * short):
        problems.append(f"太短 {seconds:.1f}s")
    if kind != "sfx" and longest(level < -60) > 2:
        problems.append("中间长时间静音")
    if kind == "ambience" and abs(level[:10].mean() - level[-10:].mean()) > 9:
        problems.append("循环接缝响度跳变")
    return problems


def embed(items: list[dict]) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    """声音向量按文件修改时间缓存，重做后只重算变了的。返回声音、描述、有人声的倾向。"""
    from clap import Clap
    clap = Clap()
    cached = dict(np.load(VECTORS)) if VECTORS.exists() else {}
    vectors = {}
    for item in items:
        path = WAV / f"{item['id']}.wav"
        key = f"{item['id']}@{path.stat().st_mtime_ns}"
        vectors[key] = cached[key] if key in cached else clap.audio(path)
    np.savez(VECTORS, **vectors)
    sounds = np.stack(list(vectors.values()))
    texts = np.concatenate([clap.texts([i["prompt"] for i in items[n:n + 64]]) for n in range(0, len(items), 64)])
    voice = (sounds @ clap.texts(SINGING).T).max(axis=1) - (sounds @ clap.texts(INSTRUMENTAL).T).max(axis=1)
    return sounds, texts, voice


def check() -> None:
    items = [i for i in catalog.load() if (WAV / f"{i['id']}.wav").exists()]
    sounds, texts, voice = embed(items)
    match, alike = sounds @ texts.T, sounds @ sounds.T
    approved = set(read(LIBRARY / "approved.json", []))
    takes, report = read(TAKES, {}), {}
    for n, item in enumerate(items):
        x, _ = sf.read(WAV / f"{item['id']}.wav", dtype="float32", always_2d=True)
        raw, _ = sf.read(RAW / f"{item['id']}.wav", dtype="float32", always_2d=True)
        problems = technical(item, x, raw)
        peers = [m for m, other in enumerate(items) if other["kind"] == item["kind"]]
        own = float(match[n, n])
        rank = sum(match[n, m] > own for m in peers) / len(peers)
        if item["kind"] != "music" and (own < MATCH or (own < MATCH_RANKED and rank > TOP)):
            problems.append(f"与描述不符 {own:.2f}")
        if item["kind"] == "music" and voice[n] > 0:
            problems.append(f"疑似有人声 {voice[n]:.2f}")
        twins = [items[m]["name"] for m in peers if m < n and alike[n, m] > TWIN]
        if twins:
            problems.append(f"与「{twins[0]}」几乎一样")
        report[item["id"]] = {"name": item["name"], "take": takes.get(item["id"], 0), "match": round(own, 3),
                              "voice": round(float(voice[n]), 3), "seconds": round(len(x) / RATE, 2),
                              "problems": [] if item["id"] in approved else problems}
    write(REPORT, report)
    bad = {k: r for k, r in report.items() if r["problems"]}
    print(f"已检查 {len(report)}，不合格 {len(bad)}")
    for key, r in bad.items():
        print(key, r["name"], f"第 {r['take'] + 1} 次", "；".join(r["problems"]))


def reword() -> None:
    retry(lambda take: (take // WORDING + 1) * WORDING)


def retry(following=None) -> None:
    report, takes = read(REPORT, {}), read(TAKES, {})
    history = read(LIBRARY / "tried.json", {})
    TRIED.mkdir(exist_ok=True)
    moved = {}
    for key, r in report.items():
        if not r["problems"] or not following and r["take"] % WORDING + 1 >= MAX_TAKES or not (WAV / f"{key}.wav").exists():
            continue
        for folder, suffix in ((WAV, ""), (RAW, "-raw")):
            shutil.move(folder / f"{key}.wav", TRIED / f"{key}-{r['take']}{suffix}.wav")
        history = history | {f"{key}-{r['take']}": r}
        moved[key] = following(r["take"]) if following else r["take"] + 1
    write(LIBRARY / "tried.json", history)
    write(TAKES, takes | moved)
    print("要重做", len(moved))


def refinish() -> None:
    """后期处理改过以后，从原始音频重做有问题的配乐，不重新生成。"""
    items = {i["id"]: i for i in catalog.load()}
    for key, r in read(REPORT, {}).items():
        if items[key]["kind"] != "music" or not r["problems"]:
            continue
        raw, _ = sf.read(RAW / f"{key}.wav", dtype="float32", always_2d=True)
        audio = finish(raw, "music")
        part = WAV / f"{key}.part"
        sf.write(part, audio, RATE, format="WAV", subtype="PCM_16")
        part.rename(WAV / f"{key}.wav")
        print(key, r["name"], r["seconds"], "→", round(len(audio) / RATE, 1))


def settle() -> None:
    """最后一次仍不合格时，若更早的一次问题更少或分数更高，就换回那一次。"""
    report, history, takes = read(REPORT, {}), read(LIBRARY / "tried.json", {}), read(TAKES, {})
    changed = {}
    for key, r in report.items():
        if not r["problems"]:
            continue
        options = [r] + [h for k, h in history.items() if k.rsplit("-", 1)[0] == key and h["take"] // WORDING == r["take"] // WORDING]
        best = min(options, key=lambda o: (len(o["problems"]), -o["match"]))
        if best["take"] != r["take"]:
            for folder, suffix in ((WAV, ""), (RAW, "-raw")):
                shutil.copy(TRIED / f"{key}-{best['take']}{suffix}.wav", folder / f"{key}.wav")
            changed[key] = best["take"]
        print(key, r["name"], "用第", best["take"] + 1, "次：", "；".join(best["problems"]))
    write(TAKES, takes | changed)


if __name__ == "__main__":
    {"check": check, "refinish": refinish, "retry": retry, "reword": reword, "settle": settle}[sys.argv[1]]()
