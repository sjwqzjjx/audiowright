# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
"""把样本做成一个自带音频的试听页 out/试听.html。"""

import base64
import html
import json
import subprocess
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

HERE = Path(__file__).resolve().parent
OUT = HERE / "out"

STYLE = """
:root{color-scheme:light dark}body{font:15px/1.6 -apple-system,"PingFang SC",sans-serif;max-width:900px;margin:0 auto;padding:24px 16px 120px}
h1{font-size:24px;margin:0}h2{font-size:18px;margin:32px 0 8px}.v{border:1px solid #8884;border-radius:10px;padding:14px;margin:12px 0}
.v h3{margin:0;font-size:17px}.m{opacity:.7;font-size:13px}.t{margin:6px 0}.row{display:grid;grid-template-columns:150px 1fr;gap:10px;align-items:center;margin:6px 0}
audio{width:100%;height:36px}label{margin-right:14px}input[type=text]{width:100%;box-sizing:border-box;padding:6px;margin-top:6px;font:inherit}
footer{position:fixed;inset:auto 0 0;background:Canvas;border-top:1px solid #8884;padding:10px 16px;text-align:center}
textarea{width:100%;height:120px;box-sizing:border-box;display:none}button{font:inherit;padding:6px 16px}
@media(max-width:600px){.row{grid-template-columns:1fr;gap:2px}}
"""
SCRIPT = """
document.addEventListener('play',e=>document.querySelectorAll('audio').forEach(a=>a!==e.target&&a.pause()),true);
document.getElementById('copy').onclick=()=>{
 const lines=[...document.querySelectorAll('.v')].map(v=>{const c=v.querySelector('input:checked'),n=v.querySelector('input[type=text]').value.trim();
  return c||n?v.dataset.name+'：'+(c?c.value:'未选')+(n?'，'+n:''):null}).filter(Boolean);
 const t=document.getElementById('result');t.value=lines.join('\\n')||'还没有选择';t.style.display='block';t.select();
 navigator.clipboard?.writeText(t.value).catch(()=>{});};
"""


def encode(path: Path) -> str:
    done = subprocess.run(["ffmpeg", "-v", "error", "-i", str(path), "-c:a", "libmp3lame", "-b:a", "80k", "-f", "mp3", "-"],
                          capture_output=True, check=True)
    return base64.b64encode(done.stdout).decode()


def main() -> None:
    voices = json.loads((HERE / "voices.json").read_text())
    clips = [(v["id"] + s, OUT / d / f"{v['id']}{s}.wav") for v in voices for d, s in (("wav", ""), ("probe", "-a"), ("probe", "-b"))]
    clips = [(k, p) for k, p in clips if p.exists()]
    with ThreadPoolExecutor(8) as pool:
        audio = dict(zip([k for k, _ in clips], pool.map(encode, [p for _, p in clips])))
    body, group = [], None
    for v in voices:
        if v["dialect"] != group:
            group = v["dialect"]
            body.append(f"<h2>{group}</h2>")
        dialect = v["id"] + "-b" in audio
        rows = [("成品（参考音）", v["id"])]
        if dialect:
            rows.append(("App 念方言文本", v["id"] + "-b"))
        rows.append(("App 念普通话文本" if dialect else "App 念新句子", v["id"] + "-a"))
        players = "".join(f'<div class="row"><span>{label}</span><audio controls preload="none" src="data:audio/mpeg;base64,{audio[k]}"></audio></div>'
                          for label, k in rows)
        choices = "".join(f'<label><input type="radio" name="{v["id"]}" value="{c}"> {c}</label>' for c in ("保留", "重做", "不要"))
        engine = "VoxCPM2" if v["engine"] == "vox" else "Qwen3"
        body.append(f'<section class="v" data-name="{v["name"]}"><h3>{v["name"]}</h3>'
                    f'<div class="m">{v["gender"]} · {v["age"]} · {" / ".join(v["uses"])} · {engine}</div>'
                    f'<div class="t">{html.escape(v["text"])}</div>{players}{choices}'
                    f'<input type="text" aria-label="{v["name"]}的备注" placeholder="备注，例如：口音不地道"></section>')
    page = (f'<!doctype html><html lang="zh"><meta charset="utf-8"><meta name="viewport" content="width=device-width">'
            f"<title>内置声音样本试听</title><style>{STYLE}</style><h1>内置声音样本试听</h1>"
            f"<p>共 {len(voices)} 个。“成品”是将来供下载的文件；“App”是用配音模型克隆它之后念的句子，代表书里的实际效果。</p>"
            f'{"".join(body)}<footer><button id="copy">复制我的选择</button><textarea id="result" aria-label="选择结果"></textarea></footer>'
            f"<script>{SCRIPT}</script></html>")
    (OUT / "试听.html").write_text(page)
    print(len(voices), "个声音", len(audio), "段音频", round(len(page) / 1e6, 1), "MB")


if __name__ == "__main__":
    main()
