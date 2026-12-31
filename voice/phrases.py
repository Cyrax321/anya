"""Frame-based phrase detection. All timings use 50 ms, 16 kHz mono frames."""
from collections import deque

import numpy as np

RATE = 16000
BLOCK = RATE // 20


class PhraseDetector:
    def __init__(self):
        self.noise = 0.002
        self.pre_roll = deque(maxlen=9)
        self.reset()

    def reset(self):
        self.pre_roll.clear()
        self.frames = []
        self.quiet = self.voiced = self.onset = 0

    def push(self, frame, rms):
        if not self.frames:
            self.pre_roll.append(frame)
            if rms < max(0.005, min(0.025, self.noise * 2.8)):
                self.noise += 0.06 * (rms - self.noise)
