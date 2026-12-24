# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
"""按 review.json 重做被退回的声音：换描述、换种子，选年龄最像且不同于退回版本的成品。

make --part 1/2   生成新种子并克隆    pick   替换成品（旧版留在 out/old/*-review2.wav）
"""

import argparse
import json
import shutil

import numpy as np

import batch
from ages import AgeModel, reviewed
from batch import gathered, gender_axis, limit, measure, number, sounds_right
from make import HERE, LANGS, OUT, load_tts, say

FIRST = 40
YEARS = {("老年", "男"): "八十岁的老爷爷，年迈苍老，嗓音干涩沧桑，气息偏弱，说话缓慢",
         ("老年", "女"): "八十岁的老奶奶，年迈苍老，嗓音干涩沧桑，气息偏弱，说话缓慢",
         ("中年", "女"): "五十岁左右的中年妇女，声音成熟厚实",
         ("中年", "男"): "五十岁左右的中年男人，声音成熟厚实",
         ("少年", "男"): "十四岁的男孩，稚气未脱，嗓音年轻清亮，带少年感",
         ("少年", "女"): "十四岁的女孩，稚气未脱，嗓音年轻清亮，带少女感",
         ("青年", "男"): "二十岁出头的小伙子，声音年轻有活力",
         ("青年", "女"): "二十岁出头的姑娘，声音年轻有活力"}


# 听过之后单独改的描述
PERSONAL = {"zh124": "十六岁的高中男生，刚变完声，清朗干净的少年男声，不低沉也不尖细，慵懒，语速慢",
            "bj110": "二十四五岁的年轻女性，土生土长的北京姑娘，说地道北京话，声音年轻明亮，不幼稚也不老成，爽利大方，语速快"}


def design(v: dict) -> str:
    if v["id"] in PERSONAL:
        return PERSONAL[v["id"]]
    accent = "" if v["dialect"] == "普通话" else f"土生土长的本地人，说地道{v['dialect']}，"
    return f"{YEARS[v['age'], v['gender']]}，{accent}{v['trait']}"


def create(todo: list[dict], tag: str, first: int) -> None:
    vox, qwen = range(first, first + 12), range(first + 12, first + 18)
    for engine, kind, takes in (("vox", "vox", vox), ("qwen", "design", qwen)):
        jobs = [(v, k) for v in todo for k in takes if not (OUT / "cand" / f"{v['id']}-{k}.wav").exists()]
        model = load_tts(kind) if jobs else None
        for v, k in jobs:
            extra = {"lang_code": LANGS[v["lang"]]} if engine == "qwen" else {}
            say(model, OUT / "cand" / f"{v['id']}-{k}.wav", number(v) * 100 + k, text=v["seed_text"], instruct=design(v), **extra)
    model = load_tts("vox")
    files = []
    for v in todo:
        for k in (*vox, *qwen):
            seed, path = (OUT / d / f"{v['id']}-{k}.wav" for d in ("cand", "trial"))
            if not seed.exists():
                continue
            if not path.exists():
                say(model, path, number(v) + k, text=v["text"], ref_audio=str(seed), prompt_audio=str(seed), prompt_text=v["seed_text"])
            files.append((path.stem, path, v["text"]))
    measure(files, OUT / f"measure-trial-rework-{tag}.json")


def manly(v: dict, m: dict, axis: np.ndarray, middle: float) -> bool:
    """已变声的少年：音高和声纹都要在男声一侧。"""
    return v["id"] != "zh124" or (135 < m["pitch"] < 235 and float(np.dot(m["print"], axis)) < middle)


def pick(voices: list[dict], todo: list[dict], first: int) -> None:
    wavs, tries, rejected = gathered("wav"), gathered("trial"), reviewed()
    first_version = OUT / "review2-wav.json"
    if not first_version.exists():
        first_version.write_text(json.dumps({v["id"]: wavs[v["id"]] for v in todo}, ensure_ascii=False))
    wavs = wavs | {k: m for k, m in json.loads(first_version.read_text()).items() if k in {v["id"] for v in todo}}
    ages = AgeModel(voices, wavs, rejected, 200.0)
    kept = [v for v in voices if v["id"] not in rejected]
    axis, middle = gender_axis({v["id"]: wavs[v["id"]] for v in kept}, {v["id"]: v for v in voices})
    chosen: dict[str, dict] = {}
    prints = {v["id"]: np.array(wavs[v["id"]]["print"]) for v in kept}
    for v in todo:
        before, scored = np.array(wavs[v["id"]]["print"]), []
        was = ages.score(v, wavs[v["id"]])  # 首次运行时才是旧版
        for key, m in tries.items():
            owner, k = key.rsplit("-", 1)
            if owner != v["id"] or int(k) < first:
                continue
            near = max(float(np.dot(m["print"], e)) for e in prints.values())
            same, fit = float(np.dot(m["print"], before)), ages.score(v, m)
            fault = (2.0 * (not (sounds_right(v, m, axis, middle) and manly(v, m, axis, middle))) + 5 * max(0.0, m["cer"] - limit(v)) + 3 * max(0.0, near - 0.66)
                     + 2 * max(0.0, same - 0.5) + 0.1 * max(0.0, m["seconds"] - 21) + 0.3 * max(0.0, 10 - m["seconds"]))
            scored.append((fit - fault, k, fit, near, same, fault, m))
        _, k, fit, near, same, fault, m = max(scored, key=lambda s: s[0])
        print(v["id"], v["name"], v["age"], v["dialect"], f"#{k} 年龄分 {was:.2f}→{fit:.2f} 与旧版 {same:.2f} 最像他人 {near:.2f}",
              f"{m['seconds']}秒 音高 {m['pitch']:.0f} 字错 {m['cer']}", "" if fault < 0.1 else f"有瑕疵 {fault:.2f}")
        (OUT / "old").mkdir(exist_ok=True)
        backup = OUT / "old" / f"{v['id']}-review2.wav"
        if not backup.exists():
            shutil.copy(OUT / "wav" / f"{v['id']}.wav", backup)
        shutil.copy(OUT / "trial" / f"{v['id']}-{k}.wav", OUT / "wav" / f"{v['id']}.wav")
        shutil.copy(OUT / "cand" / f"{v['id']}-{k}.wav", OUT / "seed" / f"{v['id']}.wav")
        prints = prints | {v["id"]: np.array(m["print"])}
        spare: list[dict] = []
        for option in sorted(scored, key=lambda s: -s[0]):
            taken = [m, *spare]
            if len(spare) < 4 and all(float(np.dot(option[-1]["print"], t["print"])) < 0.85 for t in taken):
                spare = [*spare, option[-1] | {"key": f"{v['id']}-{option[1]}"}]
        chosen = chosen | {v["id"]: {"key": f"{v['id']}-{k}", "spare": [o["key"] for o in spare]}}
    (OUT / "rework.json").write_text(json.dumps(chosen, ensure_ascii=False, indent=1))


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("stage", choices=["make", "pick"])
    parser.add_argument("--part", default="1/1")
    parser.add_argument("--first", type=int, default=FIRST, help="新候选的起始编号，每轮 9 个")
    parser.add_argument("--only", default="")
    args = parser.parse_args()
    voices = json.loads((HERE / "library.json").read_text())
    redo = set(json.loads((HERE / "review.json").read_text())["重做"])
    todo = [v for v in voices if v["id"] in redo]
    part, parts = map(int, args.part.split("/"))
    if args.stage == "make":
        create([v for v in todo if not args.only or v["id"] in args.only.split(",")][part - 1::parts], f"{part}of{parts}", args.first)
    else:
        pick(voices, todo, args.first)


if __name__ == "__main__":
    main()
