# 说话人识别评测样本来源

## 中文（zh-01 … zh-10）

全部为本项目原创文本，按 Apache-2.0 发布，未摘录任何受版权保护的作品。

| 文件 | 风格 |
|---|---|
| zh-01 | 武侠（客栈对峙） |
| zh-02 | 都市职场（会议室） |
| zh-03 | 悬疑（书房命案） |
| zh-04 | 家庭（年夜饭） |
| zh-05 | 校园（迟到被抓） |
| zh-06 | 科幻（飞船失压） |
| zh-07 | 民国（百乐门交易） |
| zh-08 | 医院（急诊夜班） |
| zh-09 | 留学生活（伦敦房东） |
| zh-10 | 仙侠（山门扫雪） |

## 英文（en-01 … en-10）

全部取自 Project Gutenberg 公版书（https://www.gutenberg.org ，纯文本 `cache/epub/<编号>/pg<编号>.txt`）。
处理方式：合并原文的硬换行；按台词/叙述切分成行；去掉 Gutenberg 用于斜体标记的下划线（如 `_You_` → `You`）；其余文字与标点（含直引号/弯引号、`--`、`—`）保持原样。片段均为连续原文，en-10 中间未删节。

| 文件 | 书名 | 作者 | Gutenberg 编号 | 章节 |
|---|---|---|---|---|
| en-01 | Pride and Prejudice | Jane Austen | #1342 | Chapter I |
| en-02 | Pride and Prejudice | Jane Austen | #1342 | Chapter II |
| en-03 | Little Women | Louisa May Alcott | #514 | Chapter One: Playing Pilgrims |
| en-04 | The Adventures of Sherlock Holmes | Arthur Conan Doyle | #1661 | I. A Scandal in Bohemia |
| en-05 | The Adventures of Sherlock Holmes | Arthur Conan Doyle | #1661 | II. The Red-Headed League |
| en-06 | A Christmas Carol | Charles Dickens | #46 | Stave I: Marley's Ghost |
| en-07 | Alice's Adventures in Wonderland | Lewis Carroll | #11 | Chapter VII: A Mad Tea-Party |
| en-08 | Great Expectations | Charles Dickens | #1400 | Chapter I |
| en-09 | A Tale of Two Cities | Charles Dickens | #98 | Book the First, Chapter V: The Wine-shop |
| en-10 | Wuthering Heights | Emily Brontë | #768 | Chapter II |

## 标注约定

- 一行一个片段，行号（从 0 开始）即 `index`。
- 引号内台词为 `dialogue`，引号外为 `narration`（speaker 为 null）。
- 嵌套转述（如 en-05 中 Wilson 复述 Spaulding 的话）以**实际开口的外层说话人**为 speaker；外层引号跨段未闭合的段落整段算一行台词。
- 叙述中出现的、并非当场说出的引语（如 en-03 第 10 行 `She didn’t say “perhaps never,”`）不拆分，整行算叙述。
- 以目光示意的话（en-09 第 1 行 `said in a look`）按台词标注。
- `characters` 只要求列出开口说话的角色；`name` 是规范名，`aliases` 列出片段文本中出现过的其他称呼（含第一人称叙述者的 `I`）。
- 英文片段里，部分规范名取自全书、片段内并未出现（如 en-06 的 Fred、en-08 的 Magwitch、en-09 的 Jacques One/Two/Three、en-10 的 Catherine/Hareton/Lockwood），评测时应按别名或上下文匹配。
