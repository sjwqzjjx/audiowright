# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
"""把素材做成自带音频的试听页。用法：page.py <清单.json> <音频目录> <输出.html>"""

import base64
import html
import json
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

KINDS = {"music": "配乐", "ambience": "环境（循环播放）", "sfx": "音效"}
STYLE = """
:root{color-scheme:light dark}body{font:15px/1.6 -apple-system,"PingFang SC",sans-serif;max-width:860px;margin:0 auto;padding:24px 16px 160px}
h1{font-size:24px;margin:0}h2{font-size:18px;margin:32px 0 8px}
.s{display:grid;grid-template-columns:170px 1fr auto;gap:12px;align-items:center;border-bottom:1px solid #8884;padding:10px 0}
audio{width:100%;height:36px}label{margin-left:10px;white-space:nowrap}input[type=text]{grid-column:2/4;padding:5px;font:inherit}
footer{position:fixed;inset:auto 0 0;background:Canvas;border-top:1px solid #8884;padding:10px 16px;text-align:center}
textarea{width:100%;height:120px;box-sizing:border-box;display:none}button{font:inherit;padding:6px 16px}
@media(max-width:640px){.s{grid-template-columns:1fr}input[type=text]{grid-column:auto}}
"""
SCRIPT = """
document.addEventListener('play',e=>document.querySelectorAll('audio').forEach(a=>a!==e.target&&a.pause()),true);
document.getElementById('copy').onclick=()=>{
 const lines=[...document.querySelectorAll('.s')].map(v=>{const c=v.querySelector('input:checked'),n=v.querySelector('input[type=text]').value.trim();
  return c||n?v.dataset.name+'：'+(c?c.value:'未选')+(n?'，'+n:''):null}).filter(Boolean);
 const t=document.getElementById('result');t.value=lines.join('\\n')||'还没有选择';t.style.display='block';t.select();
 navigator.clipboard?.writeText(t.value).catch(()=>{});};
"""


def encode(path: Path) -> str:
    done = subprocess.run(["ffmpeg", "-v", "error", "-i", path, "-c:a", "libmp3lame", "-b:a", "160k", "-f", "mp3", "-"],
                          capture_output=True, check=True)
    return base64.b64encode(done.stdout).decode()


def row(item: dict, audio: str) -> str:
    name = html.escape(item["name"], quote=True)
    loop = " loop" if item["kind"] == "ambience" else ""
    choices = "".join(f'<label><input type="radio" name="{item["id"]}" value="{c}"> {c}</label>' for c in ("可以", "不行"))
    return (f'<section class="s" data-name="{name}"><b>{name}</b>'
            f'<audio controls{loop} preload="none" src="data:audio/mpeg;base64,{audio}"></audio><span>{choices}</span>'
            f'<input type="text" aria-label="{name}的备注" placeholder="备注，例如：听起来不像"></section>')


def main() -> None:
    source, folder, target = map(Path, sys.argv[1:4])
    items = [i for i in json.loads(source.read_text()) if (folder / f"{i['id']}.wav").exists()]
    with ThreadPoolExecutor(8) as pool:
        audio = list(pool.map(lambda i: encode(folder / f"{i['id']}.wav"), items))
    body = []
    for kind, title in KINDS.items():
        rows = [row(i, a) for i, a in zip(items, audio) if i["kind"] == kind]
        if rows:
            body.append(f"<h2>{title} · {len(rows)}</h2>{''.join(rows)}")
    target.write_text(f'<!doctype html><html lang="zh"><meta charset="utf-8"><meta name="viewport" content="width=device-width">'
                      f"<title>内置素材试听</title><style>{STYLE}</style><h1>内置素材试听</h1><p>共 {len(items)} 个。</p>"
                      f'{"".join(body)}<footer><button id="copy">复制我的选择</button><textarea id="result" aria-label="选择结果"></textarea></footer>'
                      f"<script>{SCRIPT}</script></html>")
    print(len(items), "个素材", round(target.stat().st_size / 1e6, 1), "MB")


if __name__ == "__main__":
    main()
