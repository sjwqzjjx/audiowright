# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
"""按清单生成素材。用法：make.py music|moss <清单.json> <输出目录> [--dit sft|turbo] [--only id,id]

已有的文件跳过，可以中断后接着跑。原始音频在 raw/，成品在 wav/。
清单里每条：id、kind（music / ambience / sfx）、prompt（英文）、seconds，可选 engine（music / moss）。重做次数在输出目录的 takes.json（qc.py 写），决定种子。
"""

import argparse
import json
import subprocess
import sys
import tempfile
import time
import zlib
from pathlib import Path

import numpy as np
import soundfile as sf

from common import RATE, finish

THIRDPARTY = Path.home() / "aw-thirdparty"
ACE = THIRDPARTY / "acestep.cpp/build"
ACE_MODELS = Path("/Volumes/dataspace/huggingface/hub/models--Serveurperso--ACE-Step-1.5-GGUF"
                  "/snapshots/666ac70204440867d8c01ba4b119cc79c95b370a")
MOSS_VIEW = Path("/Volumes/dataspace/aw-models/views/moss-sfx-4bit")
DITS = {"sft": "acestep-v15-sft-Q8_0.gguf", "turbo": "acestep-v15-turbo-Q4_K_M.gguf"}


def seed(item: dict) -> int:
    return zlib.crc32(f"{item['id']}/{item.get('take', 0)}".encode())


def engine(item: dict) -> str:
    """配乐默认用 ACE-Step。以音色和氛围为主、没有旋律的配乐可以写明用 moss。"""
    return item.get("engine", "music" if item["kind"] == "music" else "moss")


def save(path: Path, audio: np.ndarray, subtype: str) -> None:
    """先写临时文件再改名，中断时不会留下半个文件。"""
    path.parent.mkdir(parents=True, exist_ok=True)
    part = path.with_suffix(".part")
    sf.write(part, audio, RATE, format="WAV", subtype=subtype)
    part.rename(path)


def compose(item: dict, dit: str) -> np.ndarray:
    with tempfile.TemporaryDirectory() as tmp:
        request = Path(tmp) / "request.json"
        request.write_text(json.dumps({
            "caption": item["prompt"], "lyrics": "[Instrumental]", "duration": item["seconds"],
            "vocal_language": "unknown", "seed": seed(item), "output_format": "wav16",
            "lm_model": "acestep-5Hz-lm-1.7B-Q8_0.gguf", "synth_model": DITS[dit]}))
        for tool, source in (("ace-lm", request), ("ace-synth", Path(tmp) / "request0.json")):
            done = subprocess.run([ACE / tool, "--models", ACE_MODELS, "--request", source],
                                  capture_output=True, text=True)
            if done.returncode:
                raise RuntimeError(f"{tool} 失败：{done.stderr[-800:]}")
        audio, rate = sf.read(next(Path(tmp).glob("request0*.wav")), dtype="float32", always_2d=True)
    if rate != RATE:
        raise RuntimeError(f"采样率不对：{rate}")
    return audio


def moss():
    sys.path.insert(0, str(THIRDPARTY / "moss-soundeffect-mlx"))
    import mlx.core as mx
    from moss_sfx_mlx.pipeline_mlx import MossSoundEffectPipeline
    mx.set_cache_limit(2 << 30)
    pipe = MossSoundEffectPipeline.from_pretrained(str(MOSS_VIEW))
    return lambda item: np.array(pipe(
        prompt=item["prompt"], seconds=item["seconds"], seed=seed(item),
        progress_bar_cmd=lambda x: x).astype(mx.float32)).reshape(-1, 1)


def main() -> None:
    args = argparse.ArgumentParser()
    args.add_argument("engine", choices=["music", "moss"])
    args.add_argument("list", type=Path)
    args.add_argument("out", type=Path)
    args.add_argument("--dit", choices=DITS, default="sft")
    args.add_argument("--only", default="")
    a = args.parse_args()
    only = set(filter(None, a.only.split(",")))
    record = a.out / "takes.json"
    takes = json.loads(record.read_text()) if record.exists() else {}
    items = [i | {"take": takes.get(i["id"], 0)} for i in json.loads(a.list.read_text())
             if engine(i) == a.engine and (not only or i["id"] in only)
             and not (a.out / "wav" / f"{i['id']}.wav").exists()]
    if not items:
        return
    run = (lambda item: compose(item, a.dit)) if a.engine == "music" else moss()
    failed = 0
    for n, item in enumerate(items, 1):
        start = time.time()
        try:
            audio = run(item)
            save(a.out / "raw" / f"{item['id']}.wav", audio, "PCM_16")
            save(a.out / "wav" / f"{item['id']}.wav", finish(audio, item["kind"]), "PCM_16")
            print(f"{n}/{len(items)} {item['id']} {time.time() - start:.1f}s", flush=True)
        except (RuntimeError, ValueError, StopIteration) as error:
            failed += 1
            print(f"{n}/{len(items)} {item['id']} 失败：{error!r}", flush=True)
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
