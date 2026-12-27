# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
"""内置素材的公共路径与后期处理。音频一律为 float32、形状 (采样数, 声道)、48 kHz。"""

import os
from pathlib import Path

import numpy as np
import pyloudnorm

HERE = Path(__file__).resolve().parent
HOME = Path(os.environ.get("AW_SOUNDS_DIR", "/Volumes/dataspace/aw-sounds"))
RATE = 48_000
PEAK = 10 ** (-1.5 / 20)
LOUDNESS = {"music": -20.0, "ambience": -26.0, "sfx": -18.0}
LOOP_FADE = 2.0
SILENCE_DB = 50
MUSIC_FLOOR_DB = 42
MUSIC_GAP = 1.5


def limited(x: np.ndarray, gain: float) -> np.ndarray:
    """乘上增益，但峰值不超过上限。"""
    peak = float(np.abs(x).max())
    return x * min(gain, PEAK / peak) if peak > 0 else x


def leveled(x: np.ndarray, target: float) -> np.ndarray:
    block = min(0.4, len(x) / RATE * 0.99)
    loudness = pyloudnorm.Meter(RATE, block_size=block).integrated_loudness(x)
    return limited(x, 10 ** ((target - loudness) / 20)) if np.isfinite(loudness) else limited(x, 1.0)


def faded(x: np.ndarray, start: float, end: float) -> np.ndarray:
    a, b = min(int(start * RATE), len(x)), min(int(end * RATE), len(x))
    curve = np.ones(len(x), dtype=np.float32)
    if a:
        curve[:a] *= np.linspace(0, 1, a)
    if b:
        curve[-b:] *= np.linspace(1, 0, b)
    return x * curve[:, None]


def trimmed(x: np.ndarray, lead: float, tail: float) -> np.ndarray:
    """去掉首尾比峰值低 SILENCE_DB 以上的部分，各留一点余量。"""
    level = np.abs(x).max(axis=1)
    loud = np.flatnonzero(level > level.max() * 10 ** (-SILENCE_DB / 20))
    if not len(loud):
        return x
    return x[max(0, loud[0] - int(lead * RATE)):loud[-1] + 1 + int(tail * RATE)]


def sounding(x: np.ndarray) -> np.ndarray:
    """乐曲常提前收尾，剩一段近乎无声的尾巴，偶尔还有零星杂音。只留开头到收尾处。"""
    size = RATE // 20
    mono = x[:len(x) // size * size].mean(axis=1).reshape(-1, size)
    level = 20 * np.log10(np.sqrt((mono ** 2).mean(axis=1)) + 1e-9)
    loud = np.flatnonzero(level > level.max() - MUSIC_FLOOR_DB)
    if not len(loud):
        return x
    gaps = np.flatnonzero((np.diff(loud) > MUSIC_GAP * RATE / size) & (loud[:-1] > len(level) * 0.4))
    end = loud[gaps[0]] if len(gaps) else loud[-1]
    return x[max(0, loud[0] - 1) * size:(end + 1) * size + int(0.5 * RATE)]


def looped(x: np.ndarray, seconds: float = LOOP_FADE) -> np.ndarray:
    """把结尾等功率叠到开头，循环播放时首尾相接。长度减少 seconds。"""
    n = int(seconds * RATE)
    if len(x) < 3 * n:
        raise ValueError("音频太短，不能做循环")
    t = np.linspace(0, np.pi / 2, n, dtype=np.float32)[:, None]
    head = x[:n] * np.sin(t) + x[-n:] * np.cos(t)
    return np.concatenate([head, x[n:-n]])


def finish(x: np.ndarray, kind: str) -> np.ndarray:
    x = np.asarray(x, dtype=np.float32)
    x = x[:, None] if x.ndim == 1 else x
    x = x - x.mean(axis=0)
    if kind == "music":
        x = sounding(x)
        x = faded(x, 0.02, min(1.5, len(x) / RATE / 4))
    elif kind == "ambience":
        x = looped(x)
    else:
        x = faded(trimmed(x, 0.01, 0.08), 0.003, 0.05)
    return leveled(x, LOUDNESS[kind]).astype(np.float32)
