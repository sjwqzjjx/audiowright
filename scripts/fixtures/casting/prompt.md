你是有声书的选角助手。下面是一段小说文本，已经按句编号（从 0 开始）。请逐句判断：

1. `kind`：这一句是旁白（`narration`）还是角色说出口的台词（`dialogue`）。只要一句里包含引号内的台词，就算 `dialogue`。
2. `speaker`：台词的说话人，用这个角色在全文中最完整的名字（不要用“他”“她”“老板”这类代称，也不要用别名）。旁白一律为 `null`。说话人没有明说时，根据上下文和对话轮次推断。
3. `emotion`：从 neutral、happy、sad、angry、fear、surprise、tender、serious 中选一个。
4. `confidence`：你对 `speaker` 判断的把握，0 到 1。

同时列出所有说话的角色 `characters`：`name` 与 `speaker` 中用的名字一致；`aliases` 是文中对这个角色的其他称呼（昵称、头衔、英文名等）；`gender` 为 male、female、unknown；`age_hint` 为 child、young、adult、elder、unknown。

只输出一个 JSON 对象，不要输出任何解释或 Markdown。`segments` 必须恰好有 {{COUNT}} 项，`index` 依次为 0 到 {{LAST}}。格式：

{"segments":[{"index":0,"kind":"narration","speaker":null,"emotion":"neutral","confidence":1.0}],"characters":[{"name":"…","aliases":["…"],"gender":"male","age_hint":"adult"}]}

文本：

{{LINES}}
