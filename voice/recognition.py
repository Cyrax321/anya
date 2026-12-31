"""Offline English recognition. Older installations can still use Tiny."""
import numpy as np


def load_model(root):
    from faster_whisper import WhisperModel

    name = "whisper-base.en" if (root / "whisper-base.en/model.bin").is_file() else "whisper-tiny.en"
    return WhisperModel(str(root / name), device="cpu", compute_type="int8",
                        cpu_threads=4, num_workers=1, local_files_only=True)


