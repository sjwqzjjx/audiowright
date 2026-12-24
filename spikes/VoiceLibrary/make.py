# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
"""内置声音样本（试验用）：设计种子音 → 克隆成参考 WAV → 用 App 的配音模型再克隆 → 检查。

用法：make.py seed|clone|probe|check [--only id,id] [--take N]
已存在的文件跳过，可以中断后接着跑。输出在 out/（不进 git）。
"""

import argparse
import json
import re
import time
import unicodedata
from pathlib import Path

import librosa
import mlx.core as mx
import numpy as np
import pyloudnorm
import soundfile as sf

HERE = Path(__file__).resolve().parent
OUT = HERE / "out"
HUB = HERE.parents[1] / "models/hub"
EXTERNAL = Path("/Volumes/dataspace/aw-voices/models")
RATE = 24_000
LOUDNESS = -20.0
PEAK = 10 ** (-1.5 / 20)
LANGS = {"zh": "chinese", "en": "english", "ja": "japanese"}
PROBES = {
    "zh": "那天晚上，他一个人走了很远的路，直到看见家里的灯还亮着，才慢慢停下脚步。",
    "en": "He walked a long way that night, until he saw the light still burning at home.",
    "ja": "その夜、彼は長い道を歩き、家の明かりを見つけて、ようやく足を止めました。",
}


def snapshot(name: str) -> str:
    found = sorted((HUB / f"models--mlx-community--{name}" / "snapshots").glob("*/config.json"))
    if not found:
        raise SystemExit(f"缺少模型 {name}")
    return str(found[-1].parent)


def load_tts(kind: str):
    from mlx_audio.tts.utils import load
    path = {"vox": str(EXTERNAL / "VoxCPM2-8bit"),
            "design": snapshot("Qwen3-TTS-12Hz-1.7B-VoiceDesign-4bit") if kind == "design" else "",
            "base": snapshot("Qwen3-TTS-12Hz-1.7B-Base-8bit") if kind == "base" else ""}[kind]
    return load(path)


def finish(audio, rate: int) -> np.ndarray:
    """统一成 24 kHz 单声道，修剪首尾静音，统一响度并限制峰值。"""
    x = np.asarray(audio, dtype=np.float32).squeeze()
    if rate != RATE:
        x = librosa.resample(x, orig_sr=rate, target_sr=RATE)
    _, (a, b) = librosa.effects.trim(x, top_db=40)
    pad = int(0.12 * RATE)
    x = x[max(0, a - pad):b + pad]
    x = x * 10 ** ((LOUDNESS - pyloudnorm.Meter(RATE).integrated_loudness(x)) / 20)
    fade = int(0.02 * RATE)
    ramp = np.linspace(0, 1, fade)
    x = np.concatenate([x[:fade] * ramp, x[fade:-fade], x[-fade:] * ramp[::-1]])
    return x * min(1.0, PEAK / max(np.abs(x).max(), 1e-9))


def say(model, path: Path, seed: int, **kw) -> None:
    started = time.time()
    mx.random.seed(seed)
    parts = list(model.generate(**kw))
    rate = parts[0].sample_rate
    x = finish(np.concatenate([np.asarray(p.audio, dtype=np.float32).reshape(-1) for p in parts]), rate)
    path.parent.mkdir(parents=True, exist_ok=True)
    sf.write(path, x, RATE, subtype="PCM_16")
    spent = time.time() - started
    print(f"{path.name} {len(x) / RATE:.1f}s 用时 {spent:.1f}s RTF {spent / (len(x) / RATE):.2f}", flush=True)


def pending(voices, folder: str, suffix: str = ""):
    return [v for v in voices if not (OUT / folder / f"{v['id']}{suffix}.wav").exists()]


def seeds(voices, take: int) -> None:
    for engine, kind in (("vox", "vox"), ("qwen", "design")):
        todo = [v for v in pending(voices, "seed") if v["engine"] == engine]
        if not todo:
            continue
        model = load_tts(kind)
        for i, v in enumerate(todo):
            kw = {"text": v["seed_text"], "instruct": v["design"]}
            if engine == "qwen":
                kw["lang_code"] = LANGS[v["lang"]]
            say(model, OUT / "seed" / f"{v['id']}.wav", 1000 * take + sum(v["id"].encode()), **kw)


def clones(voices, take: int) -> None:
    for engine, kind in (("vox", "vox"), ("qwen", "base")):
        todo = [v for v in pending(voices, "wav") if v["engine"] == engine]
        if not todo:
            continue
        model = load_tts(kind)
        for v in todo:
            seed = str(OUT / "seed" / f"{v['id']}.wav")
            kw = {"text": v["text"], "ref_audio": seed}
            if engine == "qwen":
                kw |= {"ref_text": v["seed_text"], "lang_code": LANGS[v["lang"]]}
            else:
                kw |= {"prompt_audio": seed, "prompt_text": v["seed_text"]}
            say(model, OUT / "wav" / f"{v['id']}.wav", 1000 * take + 7 + sum(v["id"].encode()), **kw)


def probes(voices, take: int) -> None:
    """a = 普通话写法的句子；b = 方言写法的句子（只有方言做）。"""
    model = load_tts("base")
    for v in voices:
        jobs = [("-a", PROBES[v["lang"]])]
        if v["lang"] == "zh" and v["dialect"] != "普通话":
            jobs.append(("-b", v["seed_text"]))
        for suffix, text in jobs:
            path = OUT / "probe" / f"{v['id']}{suffix}.wav"
            if not path.exists():
                say(model, path, 1000 * take + 42, text=text, ref_audio=str(OUT / "wav" / f"{v['id']}.wav"),
                    ref_text=v["text"], lang_code=LANGS[v["lang"]])


def plain(text: str) -> str:
    text = unicodedata.normalize("NFKC", text).lower()
    return re.sub(r"[她它]", "他", re.sub(r"[\W_]+", "", text))


def check(voices) -> None:
    import jiwer
    from mlx_audio.codec.models.ecapa_tdnn.speaker import EcapaSpeakerEmbeddingExtractor
    from mlx_audio.stt.utils import load as load_stt
    asr = load_stt(snapshot("Qwen3-ASR-0.6B-4bit"))
    voiceprint = EcapaSpeakerEmbeddingExtractor.from_pretrained(EXTERNAL / "ecapa/model.safetensors")

    def embed(path):
        x, _ = librosa.load(path, sr=16_000)
        return np.asarray(voiceprint.encode(mx.array(x)))

    rows, prints = [], {}
    for v in voices:
        files = {"seed": (OUT / "seed" / f"{v['id']}.wav", v["seed_text"]),
                 "wav": (OUT / "wav" / f"{v['id']}.wav", v["text"]),
                 "a": (OUT / "probe" / f"{v['id']}-a.wav", PROBES[v["lang"]]),
                 "b": (OUT / "probe" / f"{v['id']}-b.wav", v["seed_text"])}
        row, embeds = {"id": v["id"], "name": v["name"], "dialect": v["dialect"]}, {}
        for key, (path, text) in files.items():
            if not path.exists():
                continue
            x, _ = sf.read(path)
            heard = asr.generate(str(path))
            row[key] = {"秒": round(len(x) / RATE, 1), "听写": heard.text,
                        "语言": str(getattr(heard, "language", "")),
                        "字错率": round(jiwer.cer(plain(text), plain(heard.text) or "空"), 3),
                        "削波": int((np.abs(x) > 0.99).sum())}
            embeds[key] = embed(path)
        prints[v["id"]] = embeds["wav"]
        for key in ("seed", "a", "b"):
            if key in embeds:
                row[key]["与成品相似度"] = round(float(embeds[key] @ embeds["wav"]), 3)
        rows.append(row)
        print(v["id"], v["name"], v["dialect"],
              {k: [row[k]["秒"], row[k]["字错率"], row[k].get("与成品相似度")] for k in files if k in row}, flush=True)
    ids = list(prints)
    pairs = sorted(((round(float(prints[a] @ prints[b]), 3), a, b)
                    for i, a in enumerate(ids) for b in ids[i + 1:]), reverse=True)
    print("最像的 12 对", pairs[:12])
    (OUT / "report.json").write_text(json.dumps({"声音": rows, "两两相似度": pairs}, ensure_ascii=False, indent=1))


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("stage", choices=["seed", "clone", "probe", "check"])
    parser.add_argument("--only", default="")
    parser.add_argument("--take", type=int, default=1)
    args = parser.parse_args()
    only = set(filter(None, args.only.split(",")))
    voices = [v for v in json.loads((HERE / "voices.json").read_text()) if not only or v["id"] in only]
    if args.stage == "check":
        check(voices)
    else:
        {"seed": seeds, "clone": clones, "probe": probes}[args.stage](voices, args.take)


if __name__ == "__main__":
    main()
