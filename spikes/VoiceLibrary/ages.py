# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
"""用人工保留的声音学“像不像这个年龄”：声纹 + 音高 + 语速 → 年龄段的线性判别。"""

import json

import numpy as np

from make import HERE

GROUPS = ("儿童", "少年", "青年", "中年", "老年")


def features(m: dict, text: str, english: bool) -> np.ndarray:
    pace = len(text) / m["seconds"] / (3.0 if english else 1.0)
    return np.concatenate([np.array(m["print"]) * 6, [np.log2(m["pitch"] / 200) * 1.5, (pace - 4.8) * 0.8]])


class AgeModel:
    """每个性别一个岭回归 one-vs-rest；fit 时可排除一条做留一验证。"""

    def __init__(self, voices: list[dict], wavs: dict, rejected: set[str], ridge: float = 60.0):
        self.rows = [(v, features(wavs[v["id"]], v["text"], v["lang"] == "en")) for v in voices if v["id"] not in rejected]
        self.ridge = ridge

    def score(self, v: dict, m: dict) -> float:
        """该声音像目标年龄的程度减去像其他年龄的最大程度，越大越像。"""
        x = features(m, v["text"], v["lang"] == "en")
        rows = [(o, f) for o, f in self.rows if o["gender"] == v["gender"] and o["id"] != v["id"]]
        a = np.array([np.append(f, 1.0) for _, f in rows])
        size = {g: sum(o["age"] == g for o, _ in rows) for g in GROUPS}
        weight = np.array([1.0 / size[o["age"]] for o, _ in rows]) * len(rows) / len(GROUPS)
        y = np.array([[float(o["age"] == g) for g in GROUPS] for o, _ in rows])
        solved = np.linalg.solve(a.T @ (a * weight[:, None]) + self.ridge * np.eye(a.shape[1]), a.T @ (y * weight[:, None]))
        out = dict(zip(GROUPS, np.append(x, 1.0) @ solved))
        return float(out[v["age"]] - max(s for g, s in out.items() if g != v["age"]))


def reviewed() -> set[str]:
    review = json.loads((HERE / "review.json").read_text())
    return set(review["重做"] + review["不要"])


if __name__ == "__main__":
    from batch import gathered
    voices, wavs, rejected = json.loads((HERE / "library.json").read_text()), gathered("wav"), reviewed()
    for ridge in (10.0, 60.0, 200.0):
        model = AgeModel(voices, wavs, rejected, ridge)
        s = {v["id"]: model.score(v, wavs[v["id"]]) for v in voices}
        for label, group in (("全部", GROUPS), ("老年", ("老年",)), ("少年", ("少年",)), ("青年", ("青年",))):
            bad = [s[v["id"]] for v in voices if v["id"] in rejected and v["age"] in group]
            good = [s[v["id"]] for v in voices if v["id"] not in rejected and v["age"] in group]
            auc = np.mean([[b < g for g in good] for b in bad])
            print(ridge, label, f"退回中位 {np.median(bad):.2f} 保留中位 {np.median(good):.2f} 区分力 {auc:.2f}")
