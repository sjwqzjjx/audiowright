# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
"""M0 ⑦ Step 1：把逐句合成的 wav 拼成整段，记录每句真实起止（truth.json）。

用法：python3 -I make-align-data.py <逐句 wav 目录> <lines.json> <out 前缀> gap|nogap

gap：句间插入 80–400 ms 随机静音（固定种子）；nogap：句间 0 ms。
输出 <前缀>.wav（16-bit PCM）和 <前缀>.truth.json：[{index, start_ms, end_ms}]。
只用标准库：tts-spike 写的是 float32 wav（格式码 3），wave 模块读不了，这里手动解析。
"""
import json
import random
import struct
import sys
import wave


def read_float_wav(path):
    data = open(path, "rb").read()
    pos, fmt, rate, samples = 12, None, None, None
    while pos < len(data):
        cid, size = data[pos:pos + 4], struct.unpack("<I", data[pos + 4:pos + 8])[0]
        body = data[pos + 8:pos + 8 + size]
        if cid == b"fmt ":
            fmt, channels, rate = struct.unpack("<HHI", body[:8])
            bits = struct.unpack("<H", body[14:16])[0]
        elif cid == b"data":
            if fmt == 3 and bits == 32:
                samples = list(struct.unpack(f"<{size // 4}f", body))
            elif fmt == 1 and bits == 16:
                samples = [s / 32768 for s in struct.unpack(f"<{size // 2}h", body)]
            else:
                sys.exit(f"不支持的 wav 格式 {fmt}/{bits}：{path}")
        pos += 8 + size + (size & 1)
    return rate, samples


def main():
    wav_dir, lines_path, prefix, mode = sys.argv[1:5]
    lines = json.load(open(lines_path))
    rng = random.Random(42)
    out, truth, rate = [], [], None
    for i, line in enumerate(lines):
        r, s = read_float_wav(f"{wav_dir}/{line['id']}.wav")
        rate = rate or r
        if r != rate:
            sys.exit("采样率不一致")
        if i > 0 and mode == "gap":
            out.extend([0.0] * int(rate * rng.uniform(0.08, 0.40)))
        start = len(out)
        out.extend(s)
        truth.append({"index": i, "start_ms": round(start * 1000 / rate), "end_ms": round(len(out) * 1000 / rate)})
    with wave.open(f"{prefix}.wav", "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(rate)
        w.writeframes(b"".join(struct.pack("<h", max(-32768, min(32767, int(x * 32767)))) for x in out))
    json.dump(truth, open(f"{prefix}.truth.json", "w"), indent=1)
    print(f"{prefix}.wav {len(out) / rate:.1f}s, {len(lines)} 句")


main()
