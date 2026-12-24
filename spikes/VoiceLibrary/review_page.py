# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
"""重做声音的复听页 out/library/复听.html：新版、备选、旧版并排，选完复制结果。"""

import html
import json
import shutil

from batch import gathered
from make import HERE, OUT

GOAL = OUT / "library"
STYLE = """:root{color-scheme:light dark}body{font:15px/1.55 -apple-system,"PingFang SC",sans-serif;max-width:900px;margin:0 auto;padding:20px 16px 90px}
h1{font-size:21px;margin:0}.v{border:1px solid #8884;border-radius:10px;padding:12px;margin:12px 0}.v b{font-size:17px}.m{opacity:.72;font-size:13px}
.r{display:grid;grid-template-columns:120px 1fr;gap:8px;align-items:center;margin:5px 0}audio{width:100%;height:34px}input[type=text]{font:inherit;width:100%;box-sizing:border-box;padding:5px 8px;margin-top:4px}
footer{position:fixed;inset:auto 0 0;background:Canvas;border-top:1px solid #8884;padding:10px;text-align:center}button{font:inherit;padding:6px 16px}textarea{display:none;width:96%;height:120px}"""
SCRIPT = """const S='aw-review-3';let K={};try{K=JSON.parse(localStorage.getItem(S)||'{}')}catch{}
const all=[...document.querySelectorAll('.v')];
for(const v of all){const n=v.querySelector('input[type=text]'),i=v.dataset.id,k=K[i]||{};
 if(k.c){const c=[...v.querySelectorAll('input[type=radio]')].find(r=>r.value===k.c);if(c)c.checked=true}n.value=k.n||'';
 v.oninput=()=>{K[i]={c:v.querySelector('input:checked').value,n:n.value.trim()};try{localStorage.setItem(S,JSON.stringify(K))}catch{}}}
document.addEventListener('play',e=>document.querySelectorAll('audio').forEach(a=>a!==e.target&&a.pause()),true);
document.getElementById('copy').onclick=()=>{const o=document.getElementById('out');
 o.value=all.map(v=>[v,v.querySelector('input:checked').value,v.querySelector('input[type=text]').value.trim()]).filter(([,c,n])=>c!=='新版'||n).map(([v,c,n])=>v.dataset.name+'（'+v.dataset.id+'）：'+c+(n?'，'+n:'')).join('\\n')||'重做的全部用新版';
 o.style.display='inline-block';o.select();navigator.clipboard?.writeText(o.value).catch(()=>{})};"""


def row(label: str, source: str, voice: str, choice: str | None, checked: bool = False) -> str:
    head = label if choice is None else (f'<label><input type="radio" name="{voice}" value="{choice}"{" checked" if checked else ""}> {label}</label>')
    return f'<div class="r"><span>{head}</span><audio controls preload="none" src="{source}"></audio></div>'


def main() -> None:
    voices = {v["id"]: v for v in json.loads((HERE / "library.json").read_text())}
    picked, wavs = json.loads((OUT / "rework.json").read_text()), gathered("wav")
    (GOAL / "options").mkdir(parents=True, exist_ok=True)
    cards = []
    for key, choice in picked.items():
        v = voices[key]
        rows = [row("新版", f"wav/{key}.wav", key, "新版", True), row("　书中效果", f"app/{key}.wav", key, None)]
        for name, spare in zip(("备选一", "备选二", "备选三", "备选四"), choice["spare"]):
            shutil.copy(OUT / "trial" / f"{spare}.wav", GOAL / "options")
            rows.append(row(name, f"options/{spare}.wav", key, name))
        shutil.copy(OUT / "old" / f"{key}-review2.wav", GOAL / "options")
        rows.append(row("上一版", f"options/{key}-review2.wav", key, "上一版"))
        rows.append(f'<label><input type="radio" name="{key}" value="都不行"> 都不行，再重做</label>')
        cards.append(f'<section class="v" data-id="{key}" data-name="{v["name"]}"><b>{v["name"]}</b> <b>{v["age"]}{v["gender"]}</b>'
                     f'<div class="m">{v["dialect"]} · {html.escape(v["trait"])} · {wavs[key]["seconds"]:.0f} 秒 · {key}</div><div>{html.escape(v["text"])}</div>'
                     f'{"".join(rows)}<input type="text" aria-label="{v["name"]}的备注" placeholder="备注，例如：还是太年轻"></section>')
    (GOAL / "复听.html").write_text(
        f'<!doctype html><html lang="zh"><meta charset="utf-8"><meta name="viewport" content="width=device-width"><title>重做声音复听</title><style>{STYLE}</style>'
        f"<h1>重做声音复听</h1><p>共 {len(cards)} 个，请重点听年龄像不像。默认用新版；备选更好就直接选备选。</p>{''.join(cards)}"
        f'<footer><button id="copy">复制我的选择</button><textarea id="out" aria-label="选择结果"></textarea></footer><script>{SCRIPT}</script></html>')
    print(len(cards), "个声音，备选", sum(len(c["spare"]) for c in picked.values()))


if __name__ == "__main__":
    main()
