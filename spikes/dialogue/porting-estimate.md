# SoulX-Podcast 移植到 Swift 的工作量估算

日期：2026-12-18。参考实现：`Soul-AILab/SoulX-Podcast`（Apache-2.0，PyTorch）和 `suzuke/soulx-podcast-mlx`（Apache-2.0，Python MLX，作者称各组件与 PyTorch 逐层对齐，M3 Max 上 RTF 约 0.55）。**没有参考任何 AGPL 项目的代码**（AudioSmith 里有 Swift 版，但它是 AGPL，不看）。

## 模型结构

`文本 + 说话人参考音频 → LLM（Qwen3-1.7B，生成语义 token）→ Flow Matching（token → mel）→ HiFT 声码器（mel → 波形）`，属于 CosyVoice2 系。

## 逐个组件对照

| 组件 | Python MLX 版 | Swift 里有没有现成实现 | 要新写的 | 风险 |
|---|---|---|---|---|
| 参考音频 → 语音 token | `s3_tokenizer_stage.py`（113 行），用 mlx-audio 的 `S3TokenizerV2` | ✅ `MLXAudioCodecs/S3/S3TokenizerV2.swift` | 调用胶水，约 80 行 | 低 |
| 说话人向量 | `input_prep.py` 里用 CAMPPlus（onnx） | ✅ `MLXAudioCodecs/S3Gen/CAMPPlus.swift`（Chatterbox 在用） | 权重对接，约 50 行 | 低：需确认 SoulX 的 CAMPPlus 权重和 Chatterbox 的是同一结构 |
| 提示 mel 前端 | `input_prep.py`（276 行，含脚本解析） | ✅ `S3GenMel.swift` | 文本/标签拼接、多说话人提示构造，约 250 行 | 中：Python 版 DEVLOG 记录的 bug ④（功率谱/幅度谱、slaney 归一、反射填充）要逐项对齐 |
| LLM 语义 token 生成 | `llm_stage.py`（206 行），mlx-lm Qwen3-1.7B + **RAS 采样** | ✅ mlx-swift-lm 有 Qwen3 | RAS（重复感知采样）、多轮上下文拼接，约 250 行 | 中：Python 版 bug ③（不能叠加 temperature/top_k/top_p）说明采样细节影响很大 |
| Flow Matching（token → mel） | `flow_vocoder.py`（152 行），mlx-audio `CausalMaskedDiffWithXvec` | ✅ `MLXAudioCodecs/S3Gen/FlowMatching.swift` | 参数对接，约 100 行 | 中：Python 版 bug ①（eval 模式）② （权重连续性） |
| HiFT 声码器 | 同上，mlx-audio `HiFTGenerator`（+0.01 slope 修正） | ✅ `MLXAudioCodecs/S3Gen/HiFTGenerator.swift` | 确认 slope 修正，约 30 行 | 低 |
| 长对话编排 | `pipeline.py`（207 行），`forward_longform` 多轮循环 | ❌ | 约 250 行 | 中 |
| 权重转换 | `convert_weights.py`（109 行，需要 torch） | — | 一次性离线转换；或者直接用 HF 上已转好的 `actnowai/SoulX-Podcast-1.7B-MLX-8bit`（外置盘已有） | 低 |

合计新写约 **1000 行 Swift**，大部分是编排和胶水；神经网络层都能复用 mlx-audio-swift 已有的、并且已经被 Chatterbox 验证过的模块。

## 估算

| 阶段 | 人天 |
|---|---|
| 组件对接和加载权重（tokenizer、CAMPPlus、flow、HiFT） | 2 |
| LLM 阶段 + RAS 采样 | 2 |
| 多说话人提示构造 + 长对话编排 | 2 |
| 逐层和 Python MLX 版对比调试（参照它的 DEVLOG，已知 7 个坑） | 3 |
| 封装成 `DialogueEngine`、放进 XPC 服务、内存测量 | 1 |
| **合计** | **约 10 人天** |

低于计划里定的 15 人天门槛。最终是否移植，还要看 Task 6 Step 2 的 Python 基线主观评分和 Step 4 VibeVoice / MOSS-TTSD 的对比结果。
