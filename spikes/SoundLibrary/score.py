# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
"""给一批素材打相符度分并量响度。用法：score.py <清单.json> <音频目录>"""

import json
import sys
from pathlib import Path

import numpy as np
import soundfile as sf

from clap import Clap


def main() -> None:
    source, folder = map(Path, sys.argv[1:3])
    items = [i for i in json.loads(source.read_text()) if (folder / f"{i['id']}.wav").exists()]
    clap = Clap()
    texts = clap.texts([i["prompt"] for i in items])
    sounds = np.stack([clap.audio(folder / f"{i['id']}.wav") for i in items])
    match = sounds @ texts.T
    for n, item in enumerate(items):
        peers = [m for m, other in enumerate(items) if other["kind"] == item["kind"]]
        rank = 1 + sum(match[n, m] > match[n, n] for m in peers)
        x, rate = sf.read(folder / f"{item['id']}.wav", dtype="float32", always_2d=True)
        print(f"{item['id']} {item['name']} 相符 {match[n, n]:.2f} 同类排名 {rank}/{len(peers)} "
              f"{len(x) / rate:.1f}s 峰值 {20 * np.log10(np.abs(x).max() + 1e-9):.1f} dB "
              f"均方根 {20 * np.log10(np.sqrt((x ** 2).mean()) + 1e-9):.1f} dB")


if __name__ == "__main__":
    main()
