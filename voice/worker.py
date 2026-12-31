"""Local speech I/O for Anya. The parent uses one JSON object per line on stdio."""
import argparse
import asyncio
import json
import os
import queue
import sys
import threading
import time
from pathlib import Path

os.environ.setdefault("OMP_NUM_THREADS", "2")
os.environ.setdefault("TOKENIZERS_PARALLELISM", "false")

import numpy as np
import sounddevice as sd

from phrases import BLOCK, RATE, PhraseDetector
from recognition import decode, load_model

PRINT_LOCK = threading.Lock()
KAWAII = "anya_kawaii"
VOICES = {KAWAII, "af_heart", "af_bella", "af_sky", "af_nicole"}
# Raise the playback pitch by just under three semitones. Slow synthesis by
# the same factor so the user's speed slider still controls the speaking pace.
KAWAII_PITCH = 1.175
PREVIEW = "Yay! It's me, Anya! I'm so happy you're here. What should we do first?"


def saved_voice(settings):
    # Older builds understand only the four Kokoro names. Keep their default
    # readable and distinguish an explicit choice of Heart from the old default.
    voice = settings.get("voice", "af_heart")
    if voice == "af_heart" and settings.get("kawaii", True):
        return KAWAII
    return voice if voice in VOICES else KAWAII


def emit(kind, **payload):
    with PRINT_LOCK:
        print(json.dumps({"event": kind, **payload}), flush=True)

class Speech:
    def __init__(self, root):
        self.root = root
        bundled = Path(__file__).parent / "models"
        self.recognition_root = bundled if (bundled / "whisper-base.en/model.bin").is_file() else root
        # Existing installations may have an older, smaller voice bank.
        self.voice_bank = bundled / "voices-v1.0.bin"
        if not self.voice_bank.is_file():
            self.voice_bank = root / "voices-v1.0.bin"
        self.kawaii_style = None
        self.commands = queue.Queue()
        self.utterances = queue.Queue(maxsize=3)
        self.mic_thread = None
        self.session = 0
        self.request_id = None
        self.lock = threading.RLock()
        self.enabled = threading.Event()
        self.speaking = threading.Event()
        self.cancel = threading.Event()
        self.closed = threading.Event()
        self.generation = 0
        self.voice = KAWAII
        self.speed = 1.05
        self.interruptible = False
        self.preferences = root.parent/"preferences.json"
        if self.preferences.is_file():
            try:
                saved = json.loads(self.preferences.read_text())
                self.voice = saved_voice(saved)
                self.speed = float(saved.get("speed", self.speed))
                self.interruptible = bool(saved.get("interruptible", False))
            except (OSError, ValueError, TypeError):
                pass
        self.model_lock = threading.Lock()
        self.stt = None
        self.tts = None

    def load_tts(self):
        if self.tts is None:
            from kokoro_onnx import Kokoro
            import onnxruntime as ort
            options = ort.SessionOptions()
            options.intra_op_num_threads = 4
            options.inter_op_num_threads = 1
            session = ort.InferenceSession(str(self.root/"kokoro-v1.0.int8.onnx"),
                                           sess_options=options, providers=["CPUExecutionProvider"])
            self.tts = Kokoro.from_session(session, str(self.voice_bank))
        return self.tts

    def load_stt(self):
        with self.model_lock:
            if self.stt is None:
                self.stt = load_model(self.recognition_root)
        return self.stt

    def transcribe(self, samples):
        return decode(self.load_stt(), samples)

    def listening(self, session):
        return self.enabled.is_set() and session == self.session

    def capture(self, session):
        # A new queue and detector per stream prevent stale audio after resume.
        frames = queue.Queue(maxsize=40)
        detector = PhraseDetector()

        def callback(indata, count, stamp, status):
            if not self.listening(session):
                return
            try:
                frames.put_nowait(indata[:, 0].copy())
            except queue.Full:
                pass

        try:
            with sd.InputStream(samplerate=RATE, channels=1, dtype="float32",
                                blocksize=BLOCK, callback=callback):
                with self.lock:
                    if not self.listening(session):
                        return
                    emit("listening", value=True, session=self.request_id)
                last_level = 0.0
                while self.listening(session):
                    try:
                        frame = frames.get(timeout=0.05)
                    except queue.Empty:
                        continue
                    rms = float(np.sqrt(np.mean(frame * frame)))
                    if self.speaking.is_set():
                        if self.interruptible and rms > 0.055:
                            self.cancel.set()
                            sd.stop()
                            emit("interrupted")
                        else:
                            detector.reset()
                            continue
                    if time.monotonic() - last_level > 0.1:
                        emit("level", rms=rms)
                        last_level = time.monotonic()
                    audio = detector.push(frame, rms)
                    if audio is not None and self.listening(session):
                        try:
                            self.utterances.put_nowait((session, audio))
                        except queue.Full:
                            emit("error", message="Please wait for the current phrase.")
        except Exception as error:
            with self.lock:
                if self.listening(session):
                    self.enabled.clear()
                    emit("error", message=f"Microphone unavailable: {error}")
                    emit("listening", value=False, session=self.request_id)

    def recognize(self):
        while not self.closed.is_set():
            try:
                session, audio = self.utterances.get(timeout=0.2)
            except queue.Empty:
                continue
            if not self.listening(session):
                continue
            try:
                text = self.transcribe(audio)
                with self.lock:
                    if self.listening(session) and text:
