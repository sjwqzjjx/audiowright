# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
import numpy as np
import pytest

from common import PEAK, RATE, finish, looped, sounding, trimmed


def noise(seconds, channels=1):
    return np.random.default_rng(1).normal(0, 0.1, (int(seconds * RATE), channels)).astype(np.float32)


def test_loop_seam_is_continuous():
    t = np.arange(10 * RATE) / RATE
    x = np.sin(2 * np.pi * 3.3 * t)[:, None].astype(np.float32)
    y = looped(x)
    assert len(y) == 8 * RATE
    assert abs(float(y[0, 0] - y[-1, 0])) < 0.001


def test_loop_rejects_short_audio():
    with pytest.raises(ValueError):
        looped(noise(3))


def test_trim_removes_silence():
    x = np.concatenate([np.zeros((RATE, 1)), noise(1), np.zeros((RATE, 1))])
    assert abs(len(trimmed(x, 0, 0)) - RATE) < 100


@pytest.mark.parametrize("kind,seconds,channels", [("music", 10, 2), ("ambience", 10, 1), ("sfx", 0.3, 1), ("sfx", 2, 1)])
def test_finish_limits_peak_and_keeps_channels(kind, seconds, channels):
    x = noise(seconds, channels)
    x[100] = 5
    y = finish(x, kind)
    assert np.isfinite(y).all() and np.abs(y).max() <= PEAK + 1e-6 and y.shape[1] == channels


def test_finish_handles_silence():
    assert np.isfinite(finish(np.zeros((10 * RATE, 1)), "ambience")).all()


def test_music_tail_with_a_stray_click_is_removed():
    quiet = noise(4) * 0.0005
    x = np.concatenate([quiet[:RATE * 2], noise(20), quiet, noise(0.1), quiet])
    assert abs(len(sounding(x)) / RATE - 20.5) < 0.2


def test_music_pause_near_the_start_is_kept():
    x = np.concatenate([noise(3), np.zeros((2 * RATE, 1)), noise(20)])
    assert abs(len(sounding(x)) / RATE - 25) < 0.6
