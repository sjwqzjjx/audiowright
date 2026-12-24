# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
"""people.txt + lines.txt（+ 本机 LLM 写的普通话台词）→ library.json。

LLM 端点只从环境变量读：AW_TEST_LLM_BASE_URL / _MODEL / _API_KEY。已写好的台词缓存在 out/lines-zh.json。
"""

import json
import os
import re
import urllib.request
from concurrent.futures import ThreadPoolExecutor, as_completed
from pathlib import Path

HERE = Path(__file__).resolve().parent
CACHE = HERE / "out/lines-zh.json"
CODES = {"普通话": "zh", "粤语": "yue", "四川话": "sc", "东北话": "db", "北京话": "bj", "上海话": "sh",
         "河南话": "hn", "陕西话": "sx", "英语": "en", "日语": "ja"}
JOB_WORDS = ("职业", "上班", "本店", "客官")
MOODS = ("一段独白", "对另一个人说的话", "对往事的回忆", "对眼前景象的描述", "一次争执里的回应", "出发前的叮嘱")


def people() -> list[dict]:
    head, found = None, []
    for line in (HERE / "people.txt").read_text().splitlines():
        if line.startswith("## "):
            head = line[3:].split()
        elif line.strip() and not line.startswith("#"):
            name, trait, like, uses = line.split("|")
            found.append({"name": name, "dialect": head[0], "gender": head[1], "age": head[2],
                          "trait": trait, "like": like, "uses": uses.split(",")})
    return found


def design(p: dict) -> str:
    if p["dialect"] == "英语":
        age = {"青年": "young", "中年": "middle-aged", "老年": "elderly"}[p["age"]]
        return f"A {age} {'man' if p['gender'] == '男' else 'woman'}, {p['trait']}, sounds like {p['like']}"
    if p["dialect"] == "日语":
        age = {"青年": "若い", "中年": "中年の", "老年": "高齢の"}[p["age"]]
        return f"{age}日本人{'男性' if p['gender'] == '男' else '女性'}、{p['trait']}、{p['like']}のような声"
    years = {"儿童": "六七岁的", "少年": "十五六岁的", "青年": "二十多岁的", "中年": "四十多岁的", "老年": "七十多岁的"}[p["age"]]
    who = {"儿童": {"男": "小男孩", "女": "小女孩"}, "少年": {"男": "少年", "女": "少女"}}.get(p["age"], {"男": "男性", "女": "女性"})
    accent = "" if p["dialect"] == "普通话" else f"，说地道{p['dialect']}，口音浓重"
    return f"{years}{who[p['gender']]}{accent}，{p['trait']}，听起来像{p['like']}"


def ask(p: dict, index: int) -> dict:
    prompt = (f"为有声书配音写台词。说话人：{p['age']}{p['gender']}性，声音特色：{p['trait']}；适合：{'、'.join(p['uses'])}。\n"
              f"写{MOODS[index % len(MOODS)]}，语气贴合声音特色，口语自然，标准普通话，题材随意但不要俗套。\n"
              "要求：不提说话人的职业、姓名、年龄；不用数字、英文、括号、引号、省略号、破折号、生僻字和多音字难词。\n"
              'text 为 66 到 78 个汉字的完整一段；seed 是同一个人的另一句话，18 到 26 个汉字，内容与 text 无关。\n'
              '只输出 JSON：{"seed":"…","text":"…"}')
    body = {"model": os.environ["AW_TEST_LLM_MODEL"], "messages": [{"role": "user", "content": prompt}],
            "temperature": 0.9, "chat_template_kwargs": {"enable_thinking": False}, "max_tokens": 400}
    request = urllib.request.Request(os.environ["AW_TEST_LLM_BASE_URL"].rstrip("/") + "/chat/completions",
                                     json.dumps(body).encode(),
                                     {"Content-Type": "application/json", "Authorization": f"Bearer {os.environ['AW_TEST_LLM_API_KEY']}"})
    problem = ""
    for _ in range(8):
        with urllib.request.urlopen(request, timeout=40) as reply:
            content = json.load(reply)["choices"][0]["message"]["content"] or ""
        match = re.search(r"\{[^{}]*\}", content.split("</think>")[-1], re.S)
        try:
            line = json.loads(match.group()) if match else {}
        except json.JSONDecodeError:
            line = {}
        seed, text = str(line.get("seed", "")), str(line.get("text", ""))
        size = [len(re.findall(r"[\u4e00-\u9fff]", t)) for t in (seed, text)]
        clean = not re.search(r"[A-Za-z0-9（）()“”\"「」…—]", seed + text) and not any(w in seed + text for w in JOB_WORDS)
        if 14 <= size[0] <= 32 and 58 <= size[1] <= 88 and clean:
            return {"seed": seed, "text": text}
        problem = f"{size} {content[-120:]}"
    raise ValueError(f"{p['name']} 台词不合格：{problem}")


def mandarin(todo: list[dict]) -> dict:
    CACHE.parent.mkdir(exist_ok=True)
    cache = json.loads(CACHE.read_text()) if CACHE.exists() else {}
    missing = [(i, p) for i, p in enumerate(todo) if p["name"] not in cache]
    with ThreadPoolExecutor(6) as pool:
        jobs = {pool.submit(ask, p, i): p["name"] for i, p in missing}
        for n, job in enumerate(as_completed(jobs), 1):
            try:
                cache = cache | {jobs[job]: job.result()}
            except (ValueError, OSError) as error:
                print("失败", error, flush=True)
            if n % 20 == 0 or n == len(jobs):
                CACHE.write_text(json.dumps(cache, ensure_ascii=False, indent=1))
                print("台词", len(cache), flush=True)
    return cache


def opening(text: str, latin: bool) -> str:
    """取另一段台词开头的完整句子作种子音文本。"""
    taken = ""
    for part in re.findall(r"[^。！？.!?]+[。！？.!?]+\s*", text):
        taken += part
        if len(taken) >= (60 if latin else 16):
            break
    return taken.strip()


def main() -> None:
    old = json.loads((HERE / "voices.json").read_text())
    new = people()
    names = [v["name"] for v in old + new]
    doubled = {n for n in names if names.count(n) > 1}
    if doubled:
        raise SystemExit(f"重名：{doubled}")
    pools, key = {}, None
    for line in (HERE / "lines.txt").read_text().splitlines():
        if line.startswith("## "):
            key = line[3:]
        elif line.strip():
            pools.setdefault(key, []).append(line.strip())
    dropped = set(json.loads((HERE / "review.json").read_text())["不要"])
    written = mandarin([p for p in new if p["dialect"] == "普通话"])
    count: dict[str, int] = {}
    made = []
    for p in new:
        n = count[p["dialect"]] = count.get(p["dialect"], 0) + 1
        if p["dialect"] == "普通话":
            if p["name"] not in written:
                continue
            seed, text = written[p["name"]]["seed"], written[p["name"]]["text"]
        else:
            pool = pools[p["dialect"]]
            text, seed = pool[(n - 1) % len(pool)], opening(pool[n % len(pool)], p["dialect"] == "英语")
        made.append({"id": f"{CODES[p['dialect']]}{n + 100}", "name": p["name"],
                     "lang": {"英语": "en", "日语": "ja"}.get(p["dialect"], "zh"), "dialect": p["dialect"],
                     "gender": p["gender"], "age": p["age"], "uses": p["uses"], "trait": p["trait"],
                     "engine": "qwen" if p["dialect"] == "普通话" and n % 2 else "vox",
                     "design": design(p), "seed_text": seed, "text": text})
    made = [v for v in made if v["id"] not in dropped]
    (HERE / "library.json").write_text(json.dumps(old + made, ensure_ascii=False, indent=1))
    both = old + made
    for field in ("dialect", "gender", "age"):
        print({k: sum(v[field] == k for v in both) for k in dict.fromkeys(v[field] for v in both)})
    print("合计", len(both), "其中新增", len(made))


if __name__ == "__main__":
    main()
