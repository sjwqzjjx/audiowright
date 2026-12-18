# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
"""汇总 run-tts-matrix.sh 的结果，输出 Markdown 表格。

用法：python3 -I summarize-tts-matrix.py <out/matrix> <sentences.json> <变体...>
每个变体读取 <变体>-full / <变体>-stream 两组：日志里的 M0-METRICS、check-tts 的结论、逐句 wav。
"""
import json
import re
import struct
import sys


def read_wav(path):
    """读 RIFF/WAVE（跳过 JUNK 等块），支持 16 位整数和 32 位浮点，返回 (采样率, 样本列表)。"""
    with open(path, "rb") as f:
        data = f.read()
    if data[:4] != b"RIFF" or data[8:12] != b"WAVE":
        raise ValueError(f"不是 WAV：{path}")
    pos, fmt, rate, bits = 12, None, None, None
    while pos + 8 <= len(data):
        cid, size = data[pos:pos + 4], struct.unpack("<I", data[pos + 4:pos + 8])[0]
        body = data[pos + 8:pos + 8 + size]
        if cid == b"fmt ":
            fmt, _, rate = struct.unpack("<HHI", body[:8])
            bits = struct.unpack("<H", body[14:16])[0]
        elif cid == b"data":
            if fmt == 3 and bits == 32:
                return rate, struct.unpack(f"<{len(body) // 4}f", body)
            if fmt == 1 and bits == 16:
                return rate, [s / 32768 for s in struct.unpack(f"<{len(body) // 2}h", body)]
            raise ValueError(f"不支持的 WAV 格式 fmt={fmt} bits={bits}：{path}")
        pos += 8 + size + (size & 1)
    raise ValueError(f"WAV 里没有 data 块：{path}")


def metrics(log_path):
    match = re.search(r"M0-METRICS (.*)", open(log_path, encoding="utf-8").read())
    if not match:
        raise ValueError(f"日志里没有 M0-METRICS：{log_path}")
    return json.loads(match[1])


def check_result(path):
    last = open(path, encoding="utf-8").read().strip().splitlines()[-1]
    return json.loads(last)


def compare(full_dir, stream_dir, ids):
    """逐句比较：长度差（样本数）的最大值、样本最大差、完全一致的句数。"""
    max_len_diff, max_sample_diff, identical = 0, 0.0, 0
    for sid in ids:
        _, a = read_wav(f"{full_dir}/{sid}.wav")
        _, b = read_wav(f"{stream_dir}/{sid}.wav")
        max_len_diff = max(max_len_diff, abs(len(a) - len(b)))
        diff = max((abs(x - y) for x, y in zip(a, b)), default=0.0)
        max_sample_diff = max(max_sample_diff, diff)
        identical += len(a) == len(b) and diff == 0
    return max_len_diff, max_sample_diff, identical


def main():
    root, sentences, variants = sys.argv[1], sys.argv[2], sys.argv[3:]
    ids = [it["id"] for it in json.load(open(sentences, encoding="utf-8"))]
    print("| 变体 | 解码 | 进程峰值 | 活跃峰值 | RTF | ASR 通过 | 未通过 |")
    print("|---|---|---|---|---|---|---|")
    notes = []
    for v in variants:
        for decode in ("full", "stream"):
            d = f"{root}/{v}-{decode}"
            m, c = metrics(f"{d}.log"), check_result(f"{d}.check.txt")
            passed = c["total"] - len(c["failed"])
            label = "整块" if decode == "full" else "0.8 秒小块"
            print(f"| {v} | {label} | {m['peak_memory_mb'] / 1024:.2f} GB | {m['mlx_active_peak_mb'] / 1024:.2f} GB "
                  f"| {m['rtf']:.3f} | {passed}/{c['total']} | {', '.join(c['failed']) or '—'} |")
        len_diff, sample_diff, same = compare(f"{root}/{v}-full", f"{root}/{v}-stream", ids)
        notes.append(f"- {v}：{same}/{len(ids)} 句逐样本完全一致；长度差最大 {len_diff} 个样本，样本最大差 {sample_diff:.4f}")
    print()
    print("整块 vs 小块的音频差异：")
    print("\n".join(notes))


if __name__ == "__main__":
    main()
