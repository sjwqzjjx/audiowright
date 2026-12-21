<!-- SPDX-License-Identifier: Apache-2.0 -->
<!-- Copyright 2026 The Audiowright Authors -->

# 跨批、跨章选角回归

在 `core/` 下运行。以下命令只用规则或脚本引擎，不需要凭据。

```sh
cargo test --offline -p aw-casting --test eval_long
cargo run --offline -p aw-casting --example eval -- --engine rules --long
cargo run --offline -p aw-casting --example eval -- --long --only zh-tide --verbose
cargo run --offline -p aw-casting --example eval -- --metrics --only en-03
```

`--long` 把每个子目录作为一本书，`--fixtures` 可指定另一个同结构的父目录。
章节按文件名排序，使用 `zh-01.txt` 和 `zh-01.gold.json` 这样的配对文件。
正文每个非空行对应一个金标片段，章内索引从 0 连续递增。全书沿用统一的角色规范名。
金标仅用于评分。每章单独分批，同书共享角色表，每次运行从空表开始。

两篇原创样本各有两章、56 句金标台词。第 41 句引入同姓新人，第二章有老角色回归、
另一名新人、一个旁白中的引用及一句没有引号的喊话。当前每本书的引号精确率和召回率
均为 55/56。测试另走一次真实 TXT 导入，按原始段落核对第二章的引号检测。

## 读数

- 角色分组在全书内只匹配一次。拆角统计对应多个预测组的金标角色，误合并统计对应多个金标角色的预测组。
- 批界与章界分别统计前后各五句金标台词中的分组错误。相同类型的重叠窗口只计一次。
- 漏新人只看首批之后第一次开口的人物。在首次发言批次内至少有一句分组正确且该预测组未在先前批次使用，才算发现。后续章节不能补分。
- 引号精确率和召回率按行计算。旁白误配只统计实际分配了说话人的金标旁白。
- 置信度漏检表示分组错误中置信度 ≥ 0.8 的比例，误标表示正确台词中低于阈值的比例。缺失置信度不参加统计。纯规则模式显示“无样本”。

未传 `--long` 时仍按原来的 20 段独立评分，可选 `--metrics` 打印上述指标。
离线复算可将全书逐行预测和可选置信度填入 `Predictions`，调用 `Book::metrics`。
