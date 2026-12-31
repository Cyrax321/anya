"""Offline English recognition. Older installations can still use Tiny."""
import numpy as np


def load_model(root):
    from faster_whisper import WhisperModel

    name = "whisper-base.en" if (root / "whisper-base.en/model.bin").is_file() else "whisper-tiny.en"
    return WhisperModel(str(root / name), device="cpu", compute_type="int8",
                        cpu_threads=4, num_workers=1, local_files_only=True)


def decode(model, samples):
    peak = float(np.max(np.abs(samples)))
    if peak < 0.003:
        return ""
    if peak < 0.4:
        samples = samples * min(8.0, 0.4 / peak)
    segments, _ = model.transcribe(
        samples, language="en", beam_size=2, temperature=0.0, hotwords="Anya",
        condition_on_previous_text=False, vad_filter=False,
        no_speech_threshold=0.55, suppress_blank=True,
    )
    return " ".join(s.text.strip() for s in segments
                    if s.avg_logprob > -1.0 and s.no_speech_prob < 0.8).strip()
