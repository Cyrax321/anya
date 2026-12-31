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
                self.onset = 0
                return None
            self.onset += 1
            if self.onset < 2:
                return None
            self.frames = list(self.pre_roll)
            self.voiced = self.onset
            return None

        self.frames.append(frame)
        if rms >= max(0.0035, min(0.016, self.noise * 1.7)):
            self.quiet = 0
            self.voiced += 1
        else:
            self.quiet += 1

        # Hold a short fragment longer so a hesitation doesn't send a partial command.
        end = 28 if self.voiced < 12 else 25
        if self.quiet < end and len(self.frames) < 560:
            return None
        # Keep a little trailing silence, but avoid a second VAD pass cutting words.
        stop = len(self.frames) - max(0, self.quiet - 5)
        audio = np.concatenate(self.frames[:stop]) if self.voiced >= 4 else None
        self.reset()
        return audio
