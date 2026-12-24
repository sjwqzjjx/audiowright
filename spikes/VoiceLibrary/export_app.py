# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
"""由 out/library/catalog.json 生成随 App 自带的内置声音目录。

编号由目录里的 id 推出，同一个声音在每台电脑上都一样。发布后不要改动已有条目的
音频、文字稿或 id，否则旧项目会找不到声音；要换声音就用新的 id。
"""

import hashlib
import json
import uuid
import wave
from pathlib import Path

import numpy as np

HERE = Path(__file__).resolve().parent
LIBRARY = HERE / "out" / "library"
TARGET = HERE.parents[1] / "app" / "Audiowright" / "VoicePack" / "builtin-voices.json"
NAMESPACE = uuid.uuid5(uuid.NAMESPACE_URL, "https://audiowright.org/builtin-voices")
RELEASE = "https://github.com/sjwqzjjx/audiowright-voices/releases/download/v1/"
# 推荐包：普通话，按性别和年龄取的个数。
STARTER = {("男", "青年"): 6, ("男", "中年"): 6, ("男", "老年"): 3, ("男", "少年"): 1, ("男", "儿童"): 1,
           ("女", "青年"): 6, ("女", "中年"): 4, ("女", "老年"): 2, ("女", "少年"): 1, ("女", "儿童"): 1}
TRAITS = {
    "en1": "英式口音，低沉温暖，沉稳从容", "en101": "美式口音，明亮有活力，亲切", "en102": "英式口音，轻柔沉静，略带沙哑",
    "en103": "美式口音，低沉粗粝，有压迫感", "en104": "英式口音，温暖沙哑，不紧不慢", "en105": "美式口音，清亮活泼，温暖",
    "en106": "英式口音，清冷优雅，咬字精准", "en107": "美式口音，醇厚平静，令人安心",
    "ja1": "明亮清澈，温柔", "ja101": "开朗有精神，声音略高", "ja102": "低沉沧桑，稳重", "ja103": "安静通透，语速慢",
    "ja104": "沉着知性", "ja105": "温柔沙哑，舒缓",
}


def pcm_hash(path: Path) -> str:
    """App 收到 WAV 后转成的 Float32 参考音的摘要。"""
    with wave.open(str(path)) as f:
        assert (f.getframerate(), f.getnchannels(), f.getsampwidth()) == (24_000, 1, 2), path
        samples = np.frombuffer(f.readframes(f.getnframes()), "<i2")
    return hashlib.sha256((samples.astype("<f4") / 32768).astype("<f4").tobytes()).hexdigest()


def starters(voices: list[dict]) -> set[str]:
    """每类先挑用途还没覆盖到的，并避开听起来相近的。"""
    chosen: list[dict] = []
    for (gender, age), count in STARTER.items():
        group = [v for v in voices if (v["dialect"], v["gender"], v["age"]) == ("普通话", gender, age)]
        seen: list[str] = []
        for _ in range(count):
            taken = {v["id"] for v in chosen}
            near = {s for v in chosen for s in v["similar"]}
            best = min((v for v in group if v["id"] not in taken),
                       key=lambda v: (v["id"] in near or bool(taken & set(v["similar"])),
                                      min(seen.count(u) for u in v["uses"]), len(v["similar"]), v["id"]))
            chosen.append(best)
            seen += best["uses"]
    return {v["id"] for v in chosen}


def check_published(voices: list[dict]) -> None:
    """已发布的声音只能新增，不能删改：换了内容，用到它的旧项目就找不到声音。"""
    if not TARGET.exists():
        return
    fresh = {v["id"]: v for v in voices}
    changed = [old["id"] for old in json.loads(TARGET.read_text())["voices"]
               if any(fresh.get(old["id"], {}).get(k) != old[k] for k in ("voiceID", "sha256", "transcript"))]
    if changed:
        raise SystemExit(f"这些声音已经发布，不能替换或删除，请用新编号另加：{'、'.join(changed)}")


def main() -> None:
    source = json.loads((LIBRARY / "catalog.json").read_text())["voices"]
    first = starters(source)
    voices = []
    for v in source:
        path = LIBRARY / "wav" / f"{v['id']}.wav"
        data = path.read_bytes()
        assert hashlib.sha256(data).hexdigest() == v["sha256"] and len(data) == v["bytes"], path
        assert v["transcript"] == v["transcript"].strip(), v["id"]
        kept = {k: v[k] for k in ("id", "name", "language", "dialect", "gender", "age", "uses", "seconds", "bytes",
                                  "sha256", "transcript", "similar", "model")}
        pcm, code = pcm_hash(path), str(uuid.uuid5(NAMESPACE, v["id"]))
        mark = hashlib.sha256((pcm + v["transcript"]).encode()).hexdigest()
        voices.append({**kept, "trait": TRAITS.get(v["id"], v["trait"]), "starter": v["id"] in first,
                       "voiceID": f"clone:{code}:1:{mark}", "pcmHash": pcm})
    assert len({v["pcmHash"] for v in voices}) == len({v["id"] for v in voices}) == len(voices)
    check_published(voices)
    lines = ",\n".join(json.dumps(v, ensure_ascii=False, sort_keys=True) for v in voices)
    TARGET.write_text(f'{{"version": 1, "release": "{RELEASE}", "voices": [\n{lines}\n]}}\n')
    print(len(voices), "个，推荐包：", [(v["name"], v["gender"], v["age"], v["uses"]) for v in voices if v["starter"]])


if __name__ == "__main__":
    main()
