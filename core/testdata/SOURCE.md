# 测试样本来源

## xiyouji-100k.txt

- 内容：《西游记》（吴承恩，明代）第一回至第十四回，繁体中文，约 9.9 万字（不含空白）。
- 来源：Project Gutenberg 电子书 #23962《西遊記》，
  <https://www.gutenberg.org/ebooks/23962>（下载地址 `https://www.gutenberg.org/cache/epub/23962/pg23962.txt`，2026-12-19 下载）。
- 公有领域依据：作者吴承恩卒于约 1582 年，作品早已进入公有领域；Project Gutenberg 将该书标注为美国公有领域作品。
  按 Project Gutenberg 许可，去掉其页眉、页脚和所有 “Project Gutenberg” 字样后，余下的公有领域文本可以自由使用、修改和再发布。
- 处理方法：去掉 Project Gutenberg 页眉（`*** START OF ...` 之前）和页脚（`*** END OF ...` 之后），
  从“第一回”起按回截取，累计到约 9.5 万字后在回的边界处停止。正文保持原样（包括原文的硬换行和全角缩进），
  用来覆盖 TXT 导入时“空行 / 缩进分段、续行拼接”的路径。
- 用途：M1 验收的固定样本（导入 → 建项目 → 渲染 → 导出 M4B），后续各段共用。不要修改内容，否则基准数字不可比。

## pride-and-prejudice-ch1-3.txt

- 内容：《Pride and Prejudice》（Jane Austen，1813）第一章至第三章，英文，约 3350 词。
- 来源：Project Gutenberg 电子书 #1342《Pride and Prejudice》，
  <https://www.gutenberg.org/ebooks/1342>（下载地址 `https://www.gutenberg.org/cache/epub/1342/pg1342.txt`，2026-12-21 下载）。
- 公有领域依据：作者 Jane Austen 卒于 1817 年，作品早已进入公有领域；Project Gutenberg 将该书标注为美国公有领域作品。
  按 Project Gutenberg 许可，去掉其页眉、页脚和所有 “Project Gutenberg” 字样后，余下的公有领域文本可以自由使用、修改和再发布。
- 处理方法：只取正文第一章开头到第四章标题之前；去掉 1894 年插图版的所有 `[Illustration: …]` 插图说明块
  （第一章的标题就在插图说明里，改为单独一行 `CHAPTER I.`），换行改为 LF，连续多个空行压成一个。
  其余正文保持原样（包括原文的硬换行和弯引号）。
- 用途：M2 验收的英文样本（导入 → 多人演播 → 自动选角 → 渲染 → 导出 M4B），以及 8 GB 档位的第 1 章全流程。
