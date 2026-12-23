#!/usr/bin/env python3
# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
"""本地强制对齐、逐句回听、生成盲听材料和验收判定。"""

import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import secrets
import select
import shutil
import subprocess
import tempfile
import time

from dialogue_compare import (APPROVED, BUDGET_MB, ORDER, ROOT, SPIKES, WORKER, eligible,
                              environment, error_counts, execute, groups, model, units, write)


def winners(rows):
    def complete(row):
        return (type(row.get("swaps")) is int and row["swaps"] >= 0
                and type(row.get("flow")) in (float, int) and 1 <= row["flow"] <= 5)
    return [mode for mode in ("short", "full")
            if all(complete(rows[key]) for key in (f"{lang}-{arm}" for lang in APPROVED for arm in ("line", mode)))
            and all(eligible(rows[lang+"-line"], rows[lang+"-"+mode], BUDGET_MB) for lang in APPROVED)]


def read(path):
    return json.loads(path.read_bytes())


def align(audio, texts, lang, folder):
    # 此接口也可处理自行授权的本地母带。只给对齐器音频与朗读稿，不加载角色参考音。
    languages = {"zh": "Chinese", "en": "English"}
    tokens = [units(text, lang) for text in texts]
    if not texts or not all(tokens) or any(not t for line in tokens for t in line):
        raise ValueError("有空句或无法对齐的文字")
    write(folder/"units.json", [dict(text=t, lang=languages[lang]) for line in tokens for t in line])
    execute([SPIKES/"align-spike", "--audio", audio, "--model", model("aligner"),
             "--lines", folder/"units.json", "--out", folder/"times.json",
             "--no-snap", "1", "--cache-limit-mb", "512"], folder/"align.log")
    times = read(folder/"times.json")
    if [t["index"] for t in times] != list(range(sum(map(len, tokens)))):
        raise ValueError("字数不匹配")
    return [[dict(text=token, start=stamp["start_ms"]*48, end=stamp["end_ms"]*48)
             for token, stamp in zip(line, times[offset:])]
            for line, offset in zip(tokens, offsets(tokens))]


def offsets(blocks):
    start = 0
    for block in blocks:
        yield start
        start += len(block)


def package(audio, texts, marks, joins):
    write(audio.with_suffix(".json"), dict(sha256=hashlib.sha256(audio.read_bytes()).hexdigest(),
                                           texts=texts, marks=marks, joins=joins))


def align_local(source, script, lang, folder, authorized):
    if not authorized:
        raise PermissionError("需确认有权使用这段音频和朗读稿")
    import soundfile as sf
    for path, size in [(source, 80 << 20), (script, 1 << 20)]:
        if path.is_symlink() or not path.is_file() or path.stat().st_size > size:
            raise ValueError("只接受本地普通文件")
    if script.suffix.lower() == ".srt":
        blocks = script.read_text(encoding="utf-8-sig").strip().split("\n\n")
        texts = ["\n".join(b.splitlines()[2:]) for b in blocks]
    else:
        data = read(script)
        texts = data if isinstance(data, list) else [row["text"] for row in data["lines"]]
    if not 1 <= len(texts) <= 120 or not all(isinstance(t, str) and 0 < len(t) <= 2000 for t in texts):
        raise ValueError("请选择 1 到 120 句朗读稿")
    info = sf.info(source)
    if (info.format not in ("WAV", "WAVEX") or info.channels != 1 or not 0 < info.duration <= 180
            or info.samplerate not in (24000, 48000)):
        raise ValueError("请选择 24 或 48 kHz 单声道、三分钟内的 WAV")
    folder.mkdir(mode=0o700, parents=True, exist_ok=False)
    target = folder/"master.wav"
    shutil.copyfile(source, target)
    package(target, texts, align(target, texts, lang, folder), {})


def prepare(folder, lang, mode):
    import numpy as np
    import soundfile as sf
    sample = (ROOT/f"scripts/fixtures/dialogue/scene-{lang}.json").read_bytes()
    if hashlib.sha256(sample).hexdigest() != APPROVED[lang][0]:
        raise ValueError("剧本已变更")
    texts = [line["text"] for line in json.loads(sample)["lines"]]
    chunks, marks, joins = [], [], {}
    for index, block in enumerate(groups(len(texts), mode)):
        audio = folder/f"{index}.wav"
        samples, rate = sf.read(audio, dtype="float32")
        if rate != 24000 or samples.ndim != 1 or not np.all(np.isfinite(samples)):
            raise ValueError("需要 24k 单声道")
        if index:
            joins[str(block[0])] = sum(map(len, chunks))*2
        if mode != "line":
            sub = folder/f"block-{index}"
            sub.mkdir(exist_ok=True)
            for line in align(audio, [texts[i] for i in block], lang, sub):
                for stamp in line:
                    for key in ("start", "end"):
                        stamp[key] += sum(map(len, chunks))*2
                marks.append(line)
        chunks.append(samples)
    wave = np.concatenate(chunks)
    master = folder/"master.wav"
    sf.write(master, wave, rate, subtype="FLOAT")
    package(master, texts, marks, joins)
    power = wave.astype(float)**2
    overall = power.mean()
    cuts, levels = [0], []
    for i in range(1, len(texts)):
        if str(i) in joins:
            cut = joins[str(i)]//2
        else:
            center = (marks[i-1][-1]["end"] + marks[i][0]["start"])//4
            candidates = range(center-2880, center+2881, 24)
            cut = min((p for p in candidates if max(cuts[-1]+1, 240) <= p <= len(wave)-240),
                      key=lambda p: (power[p-240:p+240].mean(), abs(p-center)))
        levels.append(round(10*math.log10(max(1e-12, power[cut-240:cut+240].mean()/overall)), 2))
        cuts.append(cut)
    cuts.append(len(wave))
    for i, (a, b) in enumerate(zip(cuts, cuts[1:])):
        if b <= a:
            raise ValueError("切点倒序")
        sf.write(folder/f"cut-{i}.wav", wave[a:b], rate, subtype="FLOAT")
    write(folder/"cuts.json", dict(frames48k=[v*2 for v in cuts], db=levels))
    return texts, levels


def transcribe(worker, path, lang):
    header = json.dumps(dict(transcribe=dict(id=path.name, path=str(path), language=lang))).encode()
    worker.stdin.write(len(header).to_bytes(4, "big")+header+bytes(4))
    worker.stdin.flush()

    def exact(size):
        buf = bytearray()
        while len(buf) < size:
            if not select.select([worker.stdout], [], [], 180)[0]:
                raise TimeoutError(path)
            block = os.read(worker.stdout.fileno(), size-len(buf))
            if not block:
                raise EOFError(path)
            buf.extend(block)
        return buf
    size = int.from_bytes(exact(4), "big")
    if not 0 < size <= 1 << 20:
        raise ValueError("回听协议错误")
    response = json.loads(exact(size))
    if exact(4) != bytes(4) or response.get("transcript", {}).get("id") != path.name:
        raise ValueError(response)
    return response["transcript"]["text"]


def measure(out):
    data = {}
    for lang, mode in ORDER:
        key = f"{lang}-{mode}"
        print("对齐", key, flush=True)
        data[key] = prepare(out/key, lang, mode)
    rows = {}
    with tempfile.TemporaryDirectory() as tmp, (out/"readback.log").open("wb") as log:
        snapshot = model("asr-0.6b")
        for name in ("config.json", "tokenizer_config.json", "model.safetensors", "vocab.json", "merges.txt"):
            (Path(tmp)/name).symlink_to((snapshot/name).resolve(strict=True))
        worker = subprocess.Popen([WORKER, "--readback", tmp], env=environment(), stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE, stderr=log, bufsize=0)
        try:
            for key, (texts, levels) in data.items():
                folder = out/key
                results = []
                start = time.monotonic()
                for i, text in enumerate(texts):
                    heard = transcribe(worker, folder/f"cut-{i}.wav", key[:2])
                    edits, size = error_counts(text, heard)
                    results.append(dict(text=text, heard=heard, edits=edits, size=size))
                write(folder/"review.json", results)
                late = results[len(texts)//2:]
                rows[key] = dict(read(folder/"metrics.json"),
                                 late_cer=sum(r["edits"] for r in late)/sum(r["size"] for r in late),
                                 missed=sum(not any(c.isalnum() for c in r["heard"]) for r in results),
                                 bad_cuts=sum(v > -30 for v in levels), swaps=None, flow=None,
                                 asr_s=round(time.monotonic()-start, 2))
                print(key, rows[key], flush=True)
        finally:
            worker.terminate()
            worker.wait(timeout=10)
    write(out/"scores.json", rows)
    blind = out/"blind"
    blind.mkdir()
    keys = list(data)
    secrets.SystemRandom().shuffle(keys)
    mapping = {f"{i+1:02d}": key for i, key in enumerate(keys)}
    for code, key in mapping.items():
        shutil.copyfile(out/key/"master.wav", blind/f"{code}.wav")
    write(out/"key.json", mapping)
    write(blind/"ratings.json", {code: dict(swaps=None, flow=None, missed=None) for code in mapping})


def reviewed(metrics, rating):
    missed = rating.get("missed")
    return dict(metrics, swaps=rating.get("swaps"), flow=rating.get("flow"),
                missed=max(metrics["missed"], missed) if type(missed) is int and missed >= 0 else None)


def adjudicate(out):
    rows = read(out/"scores.json")
    ratings = read(out/"blind/ratings.json")
    for code, key in read(out/"key.json").items():
        rows[key] = reviewed(rows[key], ratings[code])
    print("达标候选", winners(rows), "（空列表维持逐句）")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    parser.add_argument("--review", action="store_true")
    parser.add_argument("--audio", type=Path, help="只对齐本地自有母带")
    parser.add_argument("--script", type=Path, help="对白导出的 SRT、JSON 字符串数组或 M0 剧本")
    parser.add_argument("--language", choices=["zh", "en"])
    parser.add_argument("--authorized", action="store_true", help="确认已获音频和文字使用权")
    args = parser.parse_args()
    if args.audio or args.script or args.language or args.authorized:
        if args.review or not all([args.audio, args.script, args.language, args.authorized]):
            parser.error("本地母带对齐需要 --audio --script --language --authorized")
        align_local(args.audio, args.script, args.language, args.output.resolve(), args.authorized)
    else:
        (adjudicate if args.review else measure)(args.output.resolve())
