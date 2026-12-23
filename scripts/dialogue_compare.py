#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
"""M5 本机离线对照。只接受 M0 原创剧本和 VoiceDesign 合成参考音。"""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import time
import unicodedata

ROOT = Path(__file__).resolve().parents[1]
THIRD = Path(os.getenv("AW_THIRDPARTY", Path.home() / "aw-thirdparty"))
SOUL = THIRD / "soulx-podcast-mlx"
SPIKES = ROOT / "spikes/InferenceSpikes/.build-xc/Build/Products/Release"
WORKER = ROOT / "app/.build-xc/Build/Products/Release/aw-tts-worker"
# 实验前冻结门槛。每种语言分别通过，盲听接话改善至少半分；给播放留 256 MiB。
BUDGET_MB = 8192
ORDER = [("zh", "line"), ("en", "short"), ("zh", "full"),
         ("en", "line"), ("zh", "short"), ("en", "full")]
APPROVED = {
    "zh": ["eb819c6bfd30a482713e6e38da61f5694ec6105448e7c8909425de49789132c0",
           "202b3421891d2e4b2d3930ea823b6a383f413dca5eb159923cdb647cb9ea62f6",
           "f417880379b9e017139966f42f78457a6590f5f0b836becb10fe528c592f82ba"],
    "en": ["03861997d83d9fd26cb95ad8582e0fc2ee6c83a142624c8c3a0882bb29554c31",
           "a97686f31e24d1911a32864f864cb1ee7178cb1ecd5771eb3bed531d93f61cc7",
           "de47b877d52f22d500de3e8daf4c5343af53cd2180eee911eced74232d935fbf"],
}


def eligible(base, candidate, budget):
    for row in (base, candidate):
        if any(row.get(key) is None for key in ("late_cer", "missed", "bad_cuts", "swaps", "flow", "peak_mb")):
            return False
    return (all(candidate[k] <= base[k] for k in ("late_cer", "missed", "bad_cuts", "swaps"))
            and candidate["flow"] >= base["flow"] + .5 and candidate["peak_mb"] <= budget - 256)


def groups(size, mode):
    step = {"line": 1, "short": size // 2, "full": size}[mode]
    return [list(range(i, min(size, i + step))) for i in range(0, size, step)]


def units(text, lang):
    """对齐用的字词。保留重音字母，单独的破折号、省略号不成词。"""
    text = unicodedata.normalize("NFC", text).replace("\u2019", "'")
    if lang == "zh":
        found = re.findall(r"[\u3400-\u9fff]|(?:(?![\u3400-\u9fff])[^\W_]|')+", text)
    else:
        found = [re.sub(r"[^\w']|_", "", token) for token in text.split()]
    return [token for token in found if any(c.isalnum() for c in token)]


def error_counts(reference, actual):
    def clean(text):
        return [c for c in unicodedata.normalize("NFKC", text).casefold() if c.isalnum()]
    source, target = clean(reference), clean(actual)
    row = list(range(len(target) + 1))
    for i, char in enumerate(source):
        prev, row = row, [i + 1]
        for j, other in enumerate(target):
            row.append(min(prev[j] + int(char != other), prev[j+1] + 1, row[j] + 1))
    return row[-1], len(source)


def write(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2, allow_nan=False) + "\n", encoding="utf-8")


def model(name):
    # --path 分支只检查已有快照，无下载。
    return Path(subprocess.check_output([ROOT / "scripts/fetch-models.sh", "--path", name], text=True).strip())


def required(name):
    """外部资产位置由使用者指定，不猜默认路径。"""
    value = os.getenv(name)
    if not value:
        raise SystemExit(f"请先设置环境变量 {name}")
    return value


def environment():
    return dict(os.environ, HF_HUB_OFFLINE="1", TRANSFORMERS_OFFLINE="1", HF_HUB_DISABLE_TELEMETRY="1",
                HF_HUB_DISABLE_IMPLICIT_TOKEN="1", HF_HUB_CACHE=required("HF_HUB_CACHE"),
                MLX_AUDIO_PATH=str(THIRD / "mlx-audio"))


def material(lang, out):
    fixture = ROOT / f"scripts/fixtures/dialogue/scene-{lang}.json"
    script = fixture.read_bytes()
    if hashlib.sha256(script).hexdigest() != APPROVED[lang][0]:
        raise ValueError("剧本与核准的 M0 样本不一致")
    scene = json.loads(script)
    for i, role in enumerate(scene["speakers"]):
        audio = (ROOT / role["ref_wav"]).read_bytes()
        if hashlib.sha256(audio).hexdigest() != APPROVED[lang][i + 1]:
            raise ValueError("参考音和 M0 合成样本不一致")
        ref = out / f"{lang}-{i}.wav"
        ref.write_bytes(audio)
        ref.with_suffix(".txt").write_text(role["ref_text"], encoding="utf-8")
        role["ref_wav"] = str(ref)
    return scene


def execute(argv, log, cwd=ROOT, **extra):
    with log.open("wb") as f:
        result = subprocess.run(["/usr/bin/time", "-l", *argv], stdout=f, stderr=f, cwd=cwd,
                                env=dict(environment(), **extra), timeout=360)
    text = log.read_text(errors="replace")
    if result.returncode:
        raise RuntimeError(f"{log.name} 执行失败\n{text[:900]}")
    peak = re.search(r"(\d+)\s+peak memory footprint", text)
    return round(int(peak[1]) / 2**20) if peak else None


def generate(out):
    weights = Path(required("AW_SOULX_WEIGHTS"))
    required("HF_HUB_CACHE")
    out.mkdir(mode=0o700, parents=True, exist_ok=False)
    scenes = {lang: material(lang, out) for lang in APPROVED}
    paths = {key: model(key) for key in ("tts-0.6b-base", "soulx", "asr-0.6b", "aligner")}
    for file in [SPIKES / "align-spike", SPIKES / "tts-spike", WORKER, SOUL / ".venv/bin/python",
                 SOUL / "soulx_mlx/assets/mel_filters.npz", weights / "flow_mlx.safetensors", weights / "hift_mlx.safetensors"]:
        if not file.is_file():
            raise FileNotFoundError(file)
    write(out / "plan.json", dict(order=ORDER, samples=APPROVED, budgetMB=BUDGET_MB,
                                  snapshots={key: path.name for key, path in paths.items()}))
    for lang, mode in ORDER:
        scene = scenes[lang]
        folder = out / f"{lang}-{mode}"
        folder.mkdir()
        print("开始", folder.name, flush=True)
        start = time.monotonic()
        peaks = []
        if mode == "line":
            for role in scene["speakers"]:
                ref = Path(role["ref_wav"])
                inp = folder / (role["id"] + ".json")
                write(inp, [dict(id=str(i), lang=scene["lang"], text=line["text"])
                            for i, line in enumerate(scene["lines"]) if line["speaker"] == role["id"]])
                peaks.append(execute([SPIKES / "tts-spike", "--mode", "clone", "--model", paths["tts-0.6b-base"],
                                      "--decode-interval", "0.8", "--cache-limit-mb", "512",
                                      "--ref-wav", ref, "--ref-text", ref.with_suffix(".txt"),
                                      "--out", folder, "--input", inp], inp.with_suffix(".log")))
        else:
            for i, block in enumerate(groups(len(scene["lines"]), mode)):
                inp = folder / f"{i}.json"
                write(inp, dict(speakers={role["id"]: dict(prompt_audio=role["ref_wav"], prompt_text=role["ref_text"])
                                          for role in scene["speakers"]},
                                 text=[[scene["lines"][j]["speaker"], scene["lines"][j]["text"]] for j in block]))
                peaks.append(execute([SOUL / ".venv/bin/python", "-IB", "-c",
                                      "import sys,runpy,mlx.core as mx,numpy as np; mx.set_cache_limit(512<<20); "
                                      "mx.random.seed(1000); np.random.seed(1000); sys.argv=sys.argv[1:]; "
                                      "runpy.run_path('pipeline.py',run_name='__main__')",
                                      "pipeline.py", inp, paths["soulx"], folder / f"{i}.wav"],
                                     inp.with_suffix(".log"), SOUL / "soulx_mlx",
                                     SOULX_MLX_WEIGHTS=str(weights)))
        metrics = dict(peak_mb=max(peaks) if all(peaks) else None, wall_s=round(time.monotonic()-start, 2))
        print(folder.name, metrics, flush=True)
        write(folder / "metrics.json", metrics)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="新建独立输出目录")
    generate(parser.parse_args().output.resolve())
