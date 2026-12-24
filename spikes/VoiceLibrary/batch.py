# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
"""批量生成 library.json 里的声音。每步可中断续跑，用 --part 1/2 分两份并行。

cand  每人 3 个候选种子音      measure 听写、音高、声纹
pick  挑最准且最不撞音的种子    clone   克隆成参考 WAV
probe App 模型再克隆念一句     qc      检查成品（--stage wav|probe）
report 汇总，列出不合格的声音
"""

import argparse
import json
import shutil
from pathlib import Path

import librosa
import numpy as np

import make
from make import EXTERNAL, HERE, LANGS, OUT, PROBES, load_tts, plain, say, snapshot

TAKES = 3
CLOSE = 0.68
LENGTH = (9.5, 24.0)
CER = {"普通话": 0.08, "英语": 0.08, "日语": 0.2}
DIALECT_CER = 0.3


def number(v: dict) -> int:
    return sum(ord(c) * (i + 1) for i, c in enumerate(v["id"]))


def candidates(voices: list[dict], take: int) -> None:
    for engine, kind in (("vox", "vox"), ("qwen", "design")):
        todo = [(v, k) for v in voices if v["engine"] == engine
                for k in range(TAKES * (take - 1), TAKES * take) if not (OUT / "cand" / f"{v['id']}-{k}.wav").exists()]
        if not todo:
            continue
        model = load_tts(kind)
        for v, k in todo:
            kw = {"text": v["seed_text"], "instruct": v["design"]}
            if engine == "qwen":
                kw["lang_code"] = LANGS[v["lang"]]
            say(model, OUT / "cand" / f"{v['id']}-{k}.wav", number(v) * 10 + k, **kw)


def pitch(path: Path) -> float:
    x, rate = librosa.load(path, sr=16_000)
    f0 = librosa.yin(x, fmin=60, fmax=600, sr=rate, frame_length=1024, hop_length=256)
    loud = librosa.feature.rms(y=x, frame_length=1024, hop_length=256)[0][:len(f0)]
    return round(float(np.median(f0[:len(loud)][loud > np.percentile(loud, 50)])), 1)


def measure(files: list[tuple[str, Path, str]], store: Path) -> None:
    """files：键、音频、应念的文字。结果写进 store（已有的跳过）。"""
    import jiwer
    import mlx.core as mx
    import soundfile as sf
    from mlx_audio.codec.models.ecapa_tdnn.speaker import EcapaSpeakerEmbeddingExtractor
    from mlx_audio.stt.utils import load as load_stt
    done = json.loads(store.read_text()) if store.exists() else {}
    files = [(k, p, t) for k, p, t in files if p.exists() and done.get(k, {}).get("mtime") != p.stat().st_mtime]
    if not files:
        return
    asr = load_stt(snapshot("Qwen3-ASR-0.6B-4bit"))
    voiceprint = EcapaSpeakerEmbeddingExtractor.from_pretrained(EXTERNAL / "ecapa/model.safetensors")
    for n, (key, path, text) in enumerate(files, 1):
        heard = asr.generate(str(path))
        x, _ = librosa.load(path, sr=16_000)
        info = sf.info(path)
        done = done | {key: {"mtime": path.stat().st_mtime, "seconds": round(info.duration, 2),
                             "heard": heard.text, "language": str(getattr(heard, "language", "")),
                             "cer": round(jiwer.cer(plain(text), plain(heard.text) or "空"), 3), "pitch": pitch(path),
                             "print": [round(float(e), 5) for e in np.asarray(voiceprint.encode(mx.array(x)))]}}
        if n % 40 == 0 or n == len(files):
            store.write_text(json.dumps(done, ensure_ascii=False))
            print("已检查", n, "/", len(files), flush=True)


def gathered(prefix: str) -> dict:
    found: dict = {}
    for path in sorted(OUT.glob(f"measure-{prefix}-*.json")):
        # 分份方式变过时同一个声音会出现在多个文件里，取音频最新的那次测量
        found = found | {k: m for k, m in json.loads(path.read_text()).items()
                         if k not in found or m["mtime"] >= found[k]["mtime"]}
    if prefix in ("wav", "probe"):
        known = {v["id"] for v in json.loads((HERE / "library.json").read_text())}
        found = {k: m for k, m in found.items() if k in known}
    return found


def gender_ok(v: dict, hz: float) -> bool:
    if v["age"] in ("儿童", "少年"):
        return hz > 170 if v["age"] == "儿童" or v["gender"] == "女" else hz < 330
    return hz < 215 if v["gender"] == "男" else hz > 135


def gender_axis(facts: dict, by: dict[str, dict]) -> tuple[np.ndarray, float]:
    """用音高毫无歧义的成年声音求出“男 → 女”的声纹方向和分界点。"""
    adults = [(by[k.rsplit("-", 1)[0]], m) for k, m in facts.items()
              if by[k.rsplit("-", 1)[0]]["age"] in ("青年", "中年", "老年")]
    low = np.array([m["print"] for v, m in adults if v["gender"] == "男" and m["pitch"] < 150])
    high = np.array([m["print"] for v, m in adults if v["gender"] == "女" and m["pitch"] > 220])
    a, b = low.mean(0), high.mean(0)
    axis = (b - a) / np.linalg.norm(b - a)
    right = np.mean(np.concatenate([low @ axis < (a + b) @ axis / 2, high @ axis > (a + b) @ axis / 2]))
    print(f"声纹性别判断：男 {len(low)} 女 {len(high)} 段参照，自身准确率 {right:.1%}")
    return axis, float((a + b) @ axis / 2)


def sounds_right(v: dict, m: dict, axis: np.ndarray, middle: float) -> bool:
    """成年声音：音高毫无歧义就通过，模糊区间再看声纹；孩子只看音高。"""
    if v["age"] in ("儿童", "少年"):
        return gender_ok(v, m["pitch"])
    male, hz = v["gender"] == "男", m["pitch"]
    if hz < 150 or hz > 270:
        return male == (hz < 150)
    return (float(np.dot(m["print"], axis)) < middle) == male


def limit(v: dict) -> float:
    return CER.get(v["dialect"], DIALECT_CER)


def pick(voices: list[dict], final: bool) -> None:
    facts, wavs = gathered("cand"), gathered("wav")
    chosen = {k: np.array(m["print"]) for k, m in wavs.items() if (OUT / "seed" / f"{k}.wav").exists()}
    for v in voices:
        seed = OUT / "seed" / f"{v['id']}.wav"
        if v["id"] in chosen or not seed.exists():
            continue
        # 已选中但还没克隆的：按内容认出是哪个候选，用它的声纹
        source = next(p for p in (OUT / "cand").glob(f"{v['id']}-*.wav") if p.read_bytes() == seed.read_bytes())
        chosen = chosen | {v["id"]: np.array(facts[source.stem]["print"])}
    poor = []
    axis, middle = gender_axis(facts, {v["id"]: v for v in voices})
    for v in voices:
        if (OUT / "seed" / f"{v['id']}.wav").exists():
            continue
        options = [(k, m) for k, m in facts.items() if k.rsplit("-", 1)[0] == v["id"]]
        scored = []
        for key, m in options:
            near = max((float(np.dot(m["print"], e)) for e in chosen.values()), default=0.0)
            wrong = (not sounds_right(v, m, axis, middle)) * 2 + max(0.0, m["cer"] - limit(v) - 0.05) * 3
            scored.append((wrong + near, near, key, m))
        if not scored:
            raise SystemExit(f"{v['id']} 没有候选")
        score, near, key, m = min(scored, key=lambda s: s[0])
        if score > CLOSE:
            poor.append((v["id"], v["name"], round(score, 2), round(near, 2), m["pitch"], m["cer"]))
            if not final:
                continue
        (OUT / "seed").mkdir(exist_ok=True)
        shutil.copy(OUT / "cand" / f"{key}.wav", OUT / "seed" / f"{v['id']}.wav")
        chosen = chosen | {v["id"]: np.array(m["print"])}
    print("已选", len(chosen), "勉强入选", len(poor), *poor, sep="\n")


def redo(everyone: list[dict], take: int) -> None:
    """把 bad.json 里的成品挪到 out/old，用 VoxCPM2 从同一种子音重新克隆（Qwen 克隆会让音色趋同）。"""
    bad = json.loads((OUT / "bad.json").read_text())
    (OUT / "old").mkdir(exist_ok=True)
    for key in [v["id"] for v in everyone if v["id"] in bad]:
        for path in (OUT / "wav" / f"{key}.wav", OUT / "probe" / f"{key}-a.wav"):
            if path.exists():
                path.rename(OUT / "old" / f"{path.stem}-t{take}.wav")
    make.clones([v | {"engine": "vox"} for v in everyone if v["id"] in bad], take)


def rescue(mine: list[dict], store: Path, take: int) -> None:
    """顽固的不合格声音：补 3 个 VoxCPM2 种子，所有候选种子各克隆一遍，按成品选最好的。"""
    bad = json.loads((OUT / "bad.json").read_text())
    todo = [v for v in mine if v["id"] in bad]
    candidates([v | {"engine": "vox"} for v in todo], take)
    model = load_tts("vox")
    trial = OUT / "trial"
    trial.mkdir(exist_ok=True)
    for v in todo:
        for seed in sorted((OUT / "cand").glob(f"{v['id']}-*.wav")):
            if not (trial / seed.name).exists():
                say(model, trial / seed.name, number(v) + 99, text=v["text"], ref_audio=str(seed),
                    prompt_audio=str(seed), prompt_text=v["seed_text"])
    measure([(p.stem, p, v["text"]) for v in todo for p in sorted(trial.glob(f"{v['id']}-*.wav"))], store)


def settle(everyone: list[dict]) -> None:
    """汇总 rescue 的试做结果，逐个替换。"""
    tries, wavs = gathered("trial"), gathered("wav")
    axis, middle = gender_axis(wavs, {v["id"]: v for v in everyone})
    bad = json.loads((OUT / "bad.json").read_text())
    prints = {k: np.array(m["print"]) for k, m in wavs.items() if k not in bad}
    for v in [v for v in everyone if v["id"] in bad]:
        scored = []
        for key, m in tries.items():
            if key.rsplit("-", 1)[0] != v["id"] or not (OUT / "trial" / f"{key}.wav").exists():
                continue
            near = max(float(np.dot(m["print"], e)) for e in prints.values())
            late = max(0.0, m["seconds"] - 20) / 10 + max(0.0, LENGTH[0] - m["seconds"])
            wrong = (not sounds_right(v, m, axis, middle)) * 2 + max(0.0, m["cer"] - limit(v)) * 5
            scored.append((max(near, 0.5) + late + wrong, near, key, m))
        score, near, key, m = min(scored, key=lambda s: s[0])
        print(v["id"], v["name"], key, f"最像 {near:.2f} 时长 {m['seconds']} 字错率 {m['cer']} 音高 {m['pitch']}", "" if score < CLOSE else "仍勉强")
        shutil.copy(OUT / "trial" / f"{key}.wav", OUT / "wav" / f"{v['id']}.wav")
        shutil.copy(OUT / "cand" / f"{key}.wav", OUT / "seed" / f"{v['id']}.wav")
        prints = prints | {v["id"]: np.array(m["print"])}


def probes(voices: list[dict]) -> None:
    model = load_tts("base")
    for v in voices:
        path = OUT / "probe" / f"{v['id']}-a.wav"
        source = OUT / "wav" / f"{v['id']}.wav"
        if not path.exists() or path.stat().st_mtime < source.stat().st_mtime:
            native = v["lang"] == "zh" and v["dialect"] != "普通话"
            say(model, path, 42, text=v["seed_text"] if native else PROBES[v["lang"]], ref_audio=str(source),
                ref_text=v["text"], lang_code=LANGS[v["lang"]])


def report(voices: list[dict]) -> None:
    wavs, spoken = gathered("wav"), gathered("probe")
    ids = [v["id"] for v in voices if v["id"] in wavs]
    prints = np.array([wavs[i]["print"] for i in ids])
    near = prints @ prints.T
    np.fill_diagonal(near, -1)
    by = {v["id"]: v for v in voices}
    bad: dict[str, list[str]] = {v["id"]: ["没有成品"] for v in voices if v["id"] not in wavs}
    fixed = {v["id"] for v in json.loads((HERE / "voices.json").read_text())}
    axis, middle = gender_axis(wavs, by)
    for i, key in enumerate(ids):
        v, m, why = by[key], wavs[key], []
        if m["cer"] > limit(v):
            why.append(f"字错率 {m['cer']}")
        if not LENGTH[0] <= m["seconds"] <= LENGTH[1]:
            why.append(f"时长 {m['seconds']}")
        if not sounds_right(v, m, axis, middle):
            why.append(f"性别不符 音高 {m['pitch']}")
        j = int(near[i].argmax())
        # 一对里只重做一个：保留已定稿的和靠前的
        if near[i, j] > CLOSE and (ids[j] in fixed or j < i):
            why.append(f"像 {by[ids[j]]['name']} {near[i, j]:.2f}")
        said = spoken.get(key)
        if said:
            same = float(np.dot(said["print"], m["print"]))
            if same < 0.6:
                why.append(f"App 克隆后走样 {same:.2f}")
            if said["cer"] > limit(v) + 0.1:
                why.append(f"App 念错 {said['cer']}")
        if why and key not in fixed:
            bad[key] = why
    upper = near[np.triu_indices(len(ids), 1)]
    print("成品", len(ids), "两两相似度 最高 %.2f 99.9%% %.2f 中位 %.2f" % (upper.max(), np.quantile(upper, .999), np.median(upper)))
    seconds = [wavs[i]["seconds"] for i in ids]
    print("时长 最短 %.1f 中位 %.1f 最长 %.1f" % (min(seconds), np.median(seconds), max(seconds)))
    print("不合格", len(bad), *[(k, by[k]["name"], by[k]["dialect"], *w) for k, w in bad.items()], sep="\n")
    (OUT / "bad.json").write_text(json.dumps(bad, ensure_ascii=False, indent=1))


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("stage", choices=["cand", "measure", "pick", "clone", "probe", "qc", "report", "redo", "rescue", "settle"])
    parser.add_argument("--part", default="1/1")
    parser.add_argument("--take", type=int, default=1)
    parser.add_argument("--stage", dest="target", choices=["wav", "probe"], default="wav")
    parser.add_argument("--final", action="store_true", help="候选不理想也选最好的一个")
    args = parser.parse_args()
    part, parts = map(int, args.part.split("/"))
    everyone = json.loads((HERE / "library.json").read_text())
    old = {v["id"] for v in json.loads((HERE / "voices.json").read_text())}
    # 按引擎排序后交错分份，两份的模型和工作量相当
    mine = sorted(everyone, key=lambda v: v["engine"])[part - 1::parts]
    new = [v for v in mine if v["id"] not in old]
    tag = f"{part}of{parts}"
    if args.stage == "cand":
        candidates([v for v in new if not (OUT / "seed" / f"{v['id']}.wav").exists()], args.take)
    elif args.stage == "measure":
        files = [(p.stem, p, v["seed_text"]) for v in new for p in sorted((OUT / "cand").glob(f"{v['id']}-*.wav"))]
        measure(files, OUT / f"measure-cand-{tag}.json")
    elif args.stage == "pick":
        pick([v for v in everyone if v["id"] not in old], args.final)
    elif args.stage == "clone":
        make.clones([v for v in new if (OUT / "seed" / f"{v['id']}.wav").exists()], args.take)
    elif args.stage == "redo":
        redo(mine, args.take)
    elif args.stage == "rescue":
        rescue(new, OUT / f"measure-trial-{tag}.json", args.take)
    elif args.stage == "settle":
        settle(everyone)
    elif args.stage == "probe":
        probes(new)
    elif args.stage == "qc":
        native = {v["id"] for v in mine if v["lang"] == "zh" and v["dialect"] != "普通话"}
        files = [(v["id"], OUT / "wav" / f"{v['id']}.wav", v["text"]) for v in mine] if args.target == "wav" else [
            (v["id"], OUT / "probe" / f"{v['id']}-a.wav", v["seed_text"] if v["id"] in native else PROBES[v["lang"]]) for v in new]
        measure(files, OUT / f"measure-{args.target}-{tag}.json")
    else:
        report(everyone)


if __name__ == "__main__":
    main()
