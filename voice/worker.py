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
                        emit("transcript", text=text, session=self.request_id)
            except Exception as error:
                if self.listening(session):
                    emit("error", message=f"Speech recognition: {error}")

    async def synthesize(self, text):
        tts = self.load_tts()
        voice, pitch = self.voice, 1.0
        if voice == KAWAII:
            if self.kawaii_style is None:
                # Keep English pronunciation while blending the speaker styles.
                bella = tts.get_voice_style("af_bella")
                heart = tts.get_voice_style("af_heart")
                if "jf_tebukuro" in tts.get_voices():
                    self.kawaii_style = 0.45 * bella + 0.12 * heart + 0.43 * tts.get_voice_style("jf_tebukuro")
                else:
                    self.kawaii_style = 0.65 * bella + 0.35 * heart
            voice, pitch = self.kawaii_style, KAWAII_PITCH
        async for samples, rate in tts.create_stream(
                text[:1100], voice=voice, speed=self.speed / pitch,
                lang="en-us", max_phoneme_length=72):
            yield samples, round(rate * pitch)

    async def play_chunks(self, text, generation):
        async for samples, rate in self.synthesize(text):
            with self.lock:
                if self.cancel.is_set() or generation != self.generation:
                    break
                self.status("playing", frames=len(samples), sample_rate=rate)
                sd.play(samples, rate)
            await asyncio.to_thread(sd.wait)
            if self.cancel.is_set():
                break

    def speak(self, text, generation):
        with self.lock:
            if not text.strip() or generation != self.generation:
                return
            self.cancel.clear()
            self.speaking.set()
        emit("speaking", value=True, text=text)
        self.status("generating")
        try:
            asyncio.run(self.play_chunks(text, generation))
        except Exception as error:
            self.status("error", message=str(error))
            emit("error", message=f"Voice playback: {error}")
        finally:
            sd.stop()
            self.speaking.clear()
            emit("speaking", value=False)
            self.status("idle")

    def status(self, state, **details):
        path = self.root.parent/"speech-status.json"
        temporary = path.with_suffix(".tmp")
        try:
            temporary.write_text(json.dumps({"state":state,"time":time.time(),**details}))
            temporary.replace(path)
        except OSError:
            pass

    def run(self):
        threading.Thread(target=self.recognize, daemon=True).start()
        emit("ready")
        while not self.closed.is_set():
            command = self.commands.get()
            try:
                action = command.get("action")
                if action == "listen" and command.get("value", True):
                    if self.mic_thread:
                        self.mic_thread.join()
                    with self.lock:
                        if command["_session"] != self.session:
                            continue
                        self.request_id = command.get("session")
                        self.enabled.set()
                        self.mic_thread = threading.Thread(target=self.capture, args=(self.session,),
                                                           name="anya-mic", daemon=True)
                        self.mic_thread.start()
                    # Capture immediately while the model loads.
                    self.load_stt()
                elif action == "preview":
                    self.speak(PREVIEW, command["_generation"])
                elif action == "speak":
                    self.speak(str(command.get("text", "")), command["_generation"])
                elif action == "configure":
                    self.configure(command)
                elif action == "quit":
                    self.closed.set()
            except Exception as error:
                emit("error", message=str(error))

    def configure(self, command):
        voice = command.get("voice", KAWAII)
        if voice not in VOICES:
            raise ValueError("Unknown local voice")
        self.voice = voice
        self.speed = max(0.8, min(1.25, float(command.get("speed", 1.05))))
        self.interruptible = bool(command.get("interruptible", False))
        temporary = self.preferences.with_suffix(".tmp")
        temporary.write_text(json.dumps({
            "voice": "af_heart" if voice == KAWAII else voice,
            "kawaii": voice == KAWAII,
            "speed": self.speed,
            "interruptible": self.interruptible,
        }))
        temporary.replace(self.preferences)

    def submit(self, command):
        action = command.get("action")
        pause = action in {"stop", "quit"} or (action == "listen" and not command.get("value", True))
        with self.lock:
            if pause or action == "listen":
                self.enabled.clear()
                self.session += 1
                while True:
                    try:
                        self.utterances.get_nowait()
                    except queue.Empty:
                        break
            if pause or action == "cancel":
                self.generation += 1
                self.cancel.set()
                sd.stop()
            if pause:
                emit("listening", value=False, session=self.request_id)
            if action == "quit":
                self.closed.set()
            command["_session"] = self.session
            command["_generation"] = self.generation
        self.commands.put(command)

    def input(self):
        try:
            for line in sys.stdin:
                self.submit(json.loads(line))
                if self.closed.is_set():
                    return
        finally:
            if not self.closed.is_set():
                self.submit({"action": "quit"})

def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--models", type=Path, required=True)
    parser.add_argument("--self-test", type=Path)
    args = parser.parse_args()
    speech = Speech(args.models)
    if args.self_test:
        import soundfile as sf
        async def preview():
            chunks = [part async for part in speech.synthesize(PREVIEW)]
            return np.concatenate([audio for audio, _ in chunks]), chunks[0][1]

        samples, rate = asyncio.run(preview())
        sf.write(args.self_test, samples, rate)
        resampled = np.interp(np.arange(0, len(samples), rate/16000),
                              np.arange(len(samples)), samples).astype(np.float32)
        emit("self_test", transcript=speech.transcribe(resampled), seconds=len(samples)/rate)
        return
    threading.Thread(target=speech.input, daemon=True).start()
    speech.run()

if __name__ == "__main__":
    main()
