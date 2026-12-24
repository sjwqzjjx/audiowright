# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
"""整理成 out/library/：wav/、app/（App 配音模型试念）、catalog.json、试听.html。"""

import hashlib
import json
import shutil
from pathlib import Path

import numpy as np

from batch import CLOSE, gathered
from make import HERE, OUT

GOAL = OUT / "library"
MODEL = "VoxCPM2"


def trait(v: dict) -> str:
    return v.get("trait") or v["design"].split("，", 1)[-1] if v["lang"] == "zh" else v.get("trait", v["design"])


def catalog(voices: list[dict], fixed: set[str]) -> list[dict]:
    wavs, spoken = gathered("wav"), gathered("probe")
    ids = [v["id"] for v in voices]
    prints = np.array([spoken[i]["print"] for i in ids])
    near = prints @ prints.T
    np.fill_diagonal(near, -1)
    made = []
    for n, v in enumerate(voices):
        data = (GOAL / "wav" / f"{v['id']}.wav").read_bytes()
        alike = [ids[j] for j in np.argsort(-near[n]) if near[n, j] > CLOSE][:8]
        cloned = "Qwen3-TTS-Base" if v["engine"] == "qwen" and v["id"] in fixed else MODEL
        made.append({"id": v["id"], "name": v["name"], "language": v["lang"], "dialect": v["dialect"],
                     "gender": v["gender"], "age": v["age"], "uses": v["uses"], "trait": trait(v),
                     "file": f"wav/{v['id']}.wav", "seconds": wavs[v["id"]]["seconds"], "bytes": len(data),
                     "sha256": hashlib.sha256(data).hexdigest(), "transcript": v["text"], "similar": alike, "model": cloned})
    return made


PAGE = """<!doctype html><html lang="zh"><meta charset="utf-8"><meta name="viewport" content="width=device-width"><title>内置声音库试听</title><style>
:root{color-scheme:light dark}body{font:15px/1.55 -apple-system,"PingFang SC",sans-serif;max-width:980px;margin:0 auto;padding:0 16px 90px}
header{position:sticky;top:0;background:Canvas;padding:14px 0;border-bottom:1px solid #8884;z-index:1}h1{font-size:21px;margin:0 0 8px}
select,input,button{font:inherit;padding:5px 8px;margin:2px 4px 2px 0}.v{border:1px solid #8884;border-radius:10px;padding:12px;margin:10px 0}
.v b{font-size:17px}.m{opacity:.72;font-size:13px}.r{display:grid;grid-template-columns:90px 1fr;gap:8px;align-items:center;margin:5px 0}
audio{width:100%;height:34px}.v input[type=text]{width:min(420px,60%)}label{margin-right:12px}
footer{position:fixed;inset:auto 0 0;background:Canvas;border-top:1px solid #8884;padding:10px;text-align:center}textarea{display:none;width:96%;height:120px}
</style><header><h1>内置声音库试听</h1><div id="f"></div><div class="m"><span id="n"></span>。默认全部保留，只需标出要重做或不要的；选择会自动记住。</div></header>
<main id="list"></main><footer><button id="copy">复制我的选择</button><textarea id="out" aria-label="选择结果"></textarea></footer><script>
const V=__DATA__;const $=i=>document.getElementById(i);
let K={};try{K=JSON.parse(localStorage.getItem('aw-voices')||'{}')}catch{}
const F={dialect:'语言 / 方言',gender:'性别',age:'年龄',uses:'用途'};
for(const k in F){const s=document.createElement('select');s.id=k;s.setAttribute('aria-label',F[k]);
 s.append(new Option(F[k]+'：全部',''),...new Set(V.flatMap(v=>v[k])).values().map(x=>new Option(x,x)));s.onchange=draw;$('f').append(s)}
const q=document.createElement('input');q.placeholder='搜索名字或特色';q.setAttribute('aria-label','搜索');q.oninput=draw;$('f').append(q);
const el=(t,c,x)=>{const e=document.createElement(t);if(c)e.className=c;if(x)e.textContent=x;return e};
const save=()=>{try{localStorage.setItem('aw-voices',JSON.stringify(K))}catch{}};
function card(v){const d=el('section','v');d.append(el('b','',v.name),el('div','m',[v.dialect,v.gender,v.age,v.uses.join(' / '),v.trait,v.seconds.toFixed(0)+' 秒',v.id].join(' · ')),el('div','',v.transcript));
 for(const [t,p] of [['参考音',v.file],['书中效果','app/'+v.id+'.wav']]){const r=el('div','r'),a=el('audio');a.controls=true;a.preload='none';a.src=p;r.append(el('span','',t),a);d.append(r)}
 for(const c of ['保留','重做','不要']){const l=el('label'),i=el('input');i.type='radio';i.name=v.id;i.checked=(K[v.id]?.c||'保留')===c;i.onchange=()=>{K[v.id]={...K[v.id],c};save()};l.append(i,' '+c);d.append(l)}
 const n=el('input');n.type='text';n.placeholder='备注';n.setAttribute('aria-label',v.name+'的备注');n.value=K[v.id]?.n||'';n.oninput=()=>{K[v.id]={...K[v.id],n:n.value};save()};d.append(n);return d}
function draw(){const t=q.value.trim(),s=V.filter(v=>Object.keys(F).every(k=>!$(k).value||[v[k]].flat().includes($(k).value))&&(!t||(v.name+v.trait).includes(t)));
 $('n').textContent='共 '+V.length+' 个，当前显示 '+s.length+' 个';$('list').replaceChildren(...s.map(card))}
document.addEventListener('play',e=>document.querySelectorAll('audio').forEach(a=>a!==e.target&&a.pause()),true);
$('copy').onclick=()=>{const o=$('out');o.value=V.filter(v=>K[v.id]&&((K[v.id].c||'保留')!=='保留'||K[v.id].n)).map(v=>v.name+'（'+v.id+'）：'+(K[v.id].c||'保留')+(K[v.id].n?'，'+K[v.id].n:'')).join('\\n')||'全部保留';
 o.style.display='inline-block';o.select();navigator.clipboard?.writeText(o.value).catch(()=>{})};
draw();</script></html>"""


def main() -> None:
    voices = json.loads((HERE / "library.json").read_text())
    fixed = {v["id"] for v in json.loads((HERE / "voices.json").read_text())}
    for folder in ("wav", "app"):
        (GOAL / folder).mkdir(parents=True, exist_ok=True)
    for v in voices:
        shutil.copy(OUT / "wav" / f"{v['id']}.wav", GOAL / "wav")
        native = v["id"] in fixed and v["lang"] == "zh" and v["dialect"] != "普通话"
        shutil.copy(OUT / "probe" / f"{v['id']}-{'b' if native else 'a'}.wav", GOAL / "app" / f"{v['id']}.wav")
    made = catalog(voices, fixed)
    (GOAL / "catalog.json").write_text(json.dumps({"version": 1, "voices": made}, ensure_ascii=False, indent=1))
    (GOAL / "试听.html").write_text(PAGE.replace("__DATA__", json.dumps(made, ensure_ascii=False).replace("</", "<\\/")))
    hashes = {v["sha256"] for v in made}
    print(len(made), "个声音", len(hashes), "个不同文件", round(sum(v["bytes"] for v in made) / 1e6), "MB",
          "有相似声音的", sum(bool(v["similar"]) for v in made))


if __name__ == "__main__":
    main()
