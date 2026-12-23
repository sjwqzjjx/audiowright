<!-- SPDX-License-Identifier: Apache-2.0 -->
<!-- Copyright 2026 The Audiowright Authors -->

# 场景对白对照与使用说明 · 2026-12-22

## 决策

本次保留逐句默认。短段与整场在两个语种的后半段字错率都更高，未达移植条件。未把 SoulX 接到生产合成器。每个组合只用一段短剧本、一个种子跑过一次，表中字错率只说明这次小样本，不能当作模型的一般水平，也不足以证明整场合成总是更差。已生成盲听包，未进行人工盲听，串人和主观衔接暂无结论。

条件在生成前固定。中英文分别与逐句基线比较，后半段字错率、漏句、串人、切点异常数均不得增加，盲听衔接均分至少提升 0.5 分（1 至 5 分），单进程峰值不超过 8192 − 256 MiB。任何一项缺失都不能胜出。这里采用预算模拟，未在实际 8 GB 设备验证。

| 执行顺序 | 方法 | 后半段字错 | ASR 空句 | 有声切点 | 合成墙钟秒 | 峰值 MiB |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| 中文 | 逐句 | 1/77 · 1.30% | 0 | 1/9 | 26.34 | 3358 |
| 英文 | 6+6 轮 | 34/232 · 14.66% | 0 | 0/11 | 46.87 | 6338 |
| 中文 | 整场 | 27/77 · 35.06% | 0 | 0/9 | 29.61 | 6546 |
| 英文 | 逐句 | 0/232 · 0% | 0 | 0/11 | 25.89 | 3584 |
| 中文 | 5+5 轮 | 14/77 · 18.18% | 0 | 0/9 | 39.13 | 6508 |
| 英文 | 整场 | 7/232 · 3.02% | 0 | 0/11 | 28.99 | 6330 |

- 同一 M0 原创中文 10 句、英文 12 句，两个角色使用相同的四个 VoiceDesign 合成参考音及复核稿。剧本与音频经 SHA-256 白名单核对。每个组合实跑一次，未覆盖长书、多种子或口音分层。
- Qwen3 Base 0.6B 按角色分进程逐句生成，按原顺序拼回。SoulX 分块或整场生成。均串行，MLX 缓存上限 512 MiB。时间含冷启动，峰值取该组合所有生成进程中最大的 time -l peak memory footprint。对齐和 ASR 另行串行执行。
- 快照前缀为 Qwen3 Base 50f45ef0、SoulX 7d381e3a、ForcedAligner 2f652af8、ASR 313d8501。完整快照和样本摘要见本地 plan.json。
- 分块内中文按字、英文按词强制对齐，取相邻句末字和首字的时间中点，在 ±120 ms 内按 1 ms 步长找 20 ms 最低均方能量窗中心。独立生成的实际拼接边界保持原位，首尾延伸。切点高于全段 RMS −30 dB 记异常。中文逐句第四个切点为 −27.42 dB。
- 共逐句回听 66 次。表中 CER 按后半场各句归一化字符编辑距离之和除以原文字符数，NFKC、小写、去标点和空白。ASR 空句仅作为漏句下界。真实漏句、串人仍需人工核对，ASR 也可能误判。应用质检复用 M3 的 ReadbackComparison，中文按字、英文按词、数字成组。
- 本地留存 `spikes/dialogue/out/m5-20261222/`，受 Git 忽略。盲听时只打开 blind 下六个随机编号的 WAV，按原剧本记录每个编号的串人次数 swaps、整句遗漏数 missed、接话自然度 flow。漏句取人工与空句两者较大值。填好 ratings.json 再运行下方 --review。没有手填时维持逐句。

## 离线复现

使用本机已有的 M0 Release 版 tts-spike 和 align-spike、应用 Release 版 aw-tts-worker、M0 合成参考音、模型快照、SoulX 的 Python 虚拟环境及 flow/hift 权重。AW_SOULX_WEIGHTS（flow/hift 权重目录）和 HF_HUB_CACHE（模型缓存）没有默认值，必须先设置，缺少时脚本会报出变量名后退出。AW_THIRDPARTY、AW_MODEL_CACHES 可选。模型定位只调用 fetch-models.sh --path。需要本地 Metal，缺件就停止。

从仓库根目录运行，输出目录必须尚不存在。

```sh
export AW_SOULX_WEIGHTS=/path/to/soulx-weights
export HF_HUB_CACHE=/path/to/hub-cache
out=spikes/dialogue/out/m5-repeat
py="${AW_THIRDPARTY:-$HOME/aw-thirdparty}/soulx-podcast-mlx/.venv/bin/python"
python3 -B scripts/dialogue_test.py
python3 -B scripts/dialogue_compare.py "$out"
"$py" -B scripts/dialogue_measure.py "$out"
python3 -B scripts/dialogue_measure.py "$out" --review
```

## 工作室操作

“场景对白”是实验功能。它把一段连续对白单独拼成 WAV 和 SRT，用来试听和导出，不进正文、不进混音，也不改正文的声音。

1. 先在正文生成所需句子。到“场景对白”选择场景与首尾句，可含短旁白。遇标题、停顿或下个场景会拆开。单次最多 120 句、三分钟。正文里成对的 [对话] 与 [/对话]（或 [dialogue] 与 [/dialogue]）可以预选范围，但标记本身也会被朗读。界面发现标记时会提醒，点“从朗读稿去掉…”可以把本章的标记一次去掉：不改原文，可一步撤销，改过的句子需要重新合成，有云端声音时先说明费用。
2. “拼成一段”直接取正文章节拼接的声音，首尾静音裁剪、句级增益和句间停顿与正文播放一致，字幕从停顿之后算起。升级前生成的句子没有生成清单，照常使用，查不到的信息记“未知”，不需要重新合成。
3. “逐句质检”回听每一句，只标出不合格的句子。逐句拼成的段落没有别的声音可换，所以要么“重新合成”，要么听过后点“已听过”去掉标记。“重新合成”在正文里换一版，完成后自动更新到这一段，云端声音会先提示费用。远程选角到审核完成之间，没定下说话人的台词不受理，会立即说明原因。
4. 在正文改了台词、声音或句间停顿后，点“同步正文改动”，不同步不能导出。只改停顿时不需要复听。历史保存在项目的 dialogue 子目录，按首尾句查找，场景重新标记后仍能打开，最多 100 个版本。
5. 导出得到 48 kHz 单声道 WAV 和 SRT。在保存面板确认替换时，只会替换以前由对白导出的文件夹，里面有其他文件则不覆盖。

### 高级：导入整段母带

只适合已有整段录音或整场合成结果、并能自行运行对齐工具的用户。应用没有内置对齐器。需要同一目录下同名的两个文件：WAV（单声道 PCM，不超过三分钟）和 JSON（字级时间戳、朗读稿和 WAV 的 SHA-256，由下方命令生成）。朗读稿必须与所选句子完全一致，可先导出一次取得 dialogue.srt。声音库的参考音不交给此命令。

只有这种母带才会在质检不合格时逐句换用正文成品。手动“换正文成品”的句子，再次质检时不会被撤掉。

```sh
"$py" -B scripts/dialogue_measure.py spikes/dialogue/out/aligned \
    --audio /path/to/authorized.wav --script /path/to/dialogue.srt --language zh --authorized
```

XCTest 可选设置 AW_DIALOGUE_FIXTURE 指向完整对照输出目录，AW_DIALOGUE_WORKER 指向本机 aw-tts-worker，AW_DIALOGUE_MODELS 指向含 hub 的模型根目录。真实 ASR 用例还需要 zh-line 的逐句 WAV。未设置时仅跳过需要本地资产的用例。
