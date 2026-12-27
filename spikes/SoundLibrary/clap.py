# SPDX-License-Identifier: Apache-2.0
# Copyright 2026 The Audiowright Authors
"""CLAP（laion/larger_clap_general，Apache-2.0）：算声音与英文描述的相符度和声音之间的相似度。"""

from pathlib import Path

import librosa
import numpy as np
import torch
from transformers import ClapModel, ClapProcessor

MODEL = "laion/larger_clap_general"
CACHE = "/Volumes/dataspace/huggingface/cache"
WINDOW = 10
RATE = 48_000


class Clap:
    def __init__(self) -> None:
        self.device = "mps" if torch.backends.mps.is_available() else "cpu"
        self.model = ClapModel.from_pretrained(MODEL, cache_dir=CACHE, local_files_only=True).eval().to(self.device)
        self.processor = ClapProcessor.from_pretrained(MODEL, cache_dir=CACHE, local_files_only=True)

    @staticmethod
    def _unit(output) -> np.ndarray:
        x = output if isinstance(output, torch.Tensor) else output.pooler_output
        x = x.float().cpu().numpy()
        return x / np.linalg.norm(x, axis=1, keepdims=True)

    def texts(self, prompts: list[str]) -> np.ndarray:
        batch = self.processor(text=prompts, return_tensors="pt", padding=True, truncation=True).to(self.device)
        with torch.no_grad():
            return self._unit(self.model.get_text_features(**batch))

    def audio(self, path: Path) -> np.ndarray:
        """最多取三段 10 秒，向量求平均。"""
        x, _ = librosa.load(path, sr=RATE, mono=True)
        size = WINDOW * RATE
        starts = [0] if len(x) <= size else np.linspace(0, len(x) - size, 3).astype(int)
        batch = self.processor(audio=[x[s:s + size] for s in starts], sampling_rate=RATE,
                               return_tensors="pt").to(self.device)
        with torch.no_grad():
            mean = self._unit(self.model.get_audio_features(**batch)).mean(axis=0)
        return mean / np.linalg.norm(mean)
