"""Regression tests use fake audio devices and never access a microphone."""
import asyncio
import json
import threading
import unittest
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch

import numpy as np

from phrases import BLOCK, PhraseDetector
from worker import KAWAII, KAWAII_PITCH, VOICES, Speech


class PhraseTests(unittest.TestCase):
    def collect(self, *runs):
        detector = PhraseDetector()
        phrases = []
        for count, level in runs:
            frame = np.full(BLOCK, level, dtype=np.float32)
            for _ in range(count):
                result = detector.push(frame, level)
                if result is not None:
                    phrases.append(result)
        return phrases

    def test_quiet_onset_and_mid_sentence_pause(self):
        phrases = self.collect((10, .001), (14, .009), (22, .001), (18, .012), (30, .001))
        self.assertEqual(len(phrases), 1)
        self.assertEqual(len(phrases[0]), (7 + 14 + 22 + 18 + 5) * BLOCK)

    def test_long_phrase_is_not_cut_at_twelve_seconds(self):
        phrases = self.collect((300, .02), (30, .001))
        self.assertEqual(len(phrases), 1)
        self.assertGreater(len(phrases[0]), 14 * 16000)

    def test_click_and_silence_do_not_dispatch(self):
        self.assertFalse(self.collect((200, .001), (1, .3), (50, .001)))

    def test_separate_requests(self):
        self.assertEqual(len(self.collect((15, .02), (30, 0), (15, .02), (30, 0))), 2)


class VoiceStyleTests(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.models = Path(temp.name) / "models"
        self.speech = Speech(self.models)

    def test_defaults_and_legacy_preferences(self):
        self.assertEqual(self.speech.voice, KAWAII)
        for old, expected in [("af_heart", KAWAII), ("af_sky", "af_sky")]:
            self.speech.preferences.write_text(json.dumps({"voice": old, "speed": .95}))
            loaded = Speech(self.models)
            self.assertEqual(loaded.voice, expected)
            self.assertEqual(loaded.speed, .95)

    def test_all_choices_persist_and_remain_readable_by_older_builds(self):
        for voice in VOICES:
            self.speech.configure({"voice": voice})
            self.assertEqual(Speech(self.models).voice, voice)
            saved = json.loads(self.speech.preferences.read_text())
            self.assertIn(saved["voice"], VOICES - {KAWAII})

    def test_kawaii_pitch_preserves_speed_control_and_original_voices(self):
        class Engine:
            def get_voices(self):
                return ["af_heart", "af_bella", "jf_tebukuro"]

            def get_voice_style(self, name):
                return np.array([self.get_voices().index(name)], dtype=np.float32)

            async def create_stream(self, text, **kwargs):
                self.options = kwargs
                yield np.ones(8), 24000

        async def render():
            return [rate async for _, rate in self.speech.synthesize("Hello!")]

        engine = self.speech.tts = Engine()
        self.speech.speed = .91
        self.assertEqual(asyncio.run(render()), [round(24000 * KAWAII_PITCH)])
        self.assertAlmostEqual(engine.options["speed"] * KAWAII_PITCH, .91)
        np.testing.assert_allclose(engine.options["voice"], [.45 + .43 * 2])
        self.speech.voice = "af_heart"
        self.assertEqual(asyncio.run(render()), [24000])
        self.assertEqual(engine.options["voice"], "af_heart")
        self.assertEqual(engine.options["speed"], .91)


class StopTests(unittest.TestCase):
    def setUp(self):
        temp = TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.speech = Speech(Path(temp.name) / "models")
        self.speech.stt = object()
        for target in ("worker.sd.stop", "worker.emit"):
            mock = patch(target)
            self.addCleanup(mock.stop)
            self.events = mock.start()

    def test_close_stream_and_resume(self):
        s = self.speech
        opened, closed = threading.Event(), threading.Event()
        with patch("worker.sd.InputStream") as device:
            device.return_value.__enter__.side_effect = opened.set
            device.return_value.__exit__.side_effect = lambda *_: closed.set()
            thread = threading.Thread(target=s.run, daemon=True)
            thread.start()
            try:
                for _ in range(2):
                    opened.clear()
                    closed.clear()
                    s.submit({"action": "listen", "value": True})
                    self.assertTrue(opened.wait(1))
                    s.submit({"action": "stop"})
                    self.assertTrue(closed.wait(1))
                    self.assertFalse(s.enabled.is_set())
            finally:
                s.submit({"action": "quit"})
                thread.join(1)

    def test_stop_invalidates_queued_and_in_flight_audio(self):
        s = self.speech
        s.enabled.set()
        entered, release = threading.Event(), threading.Event()

        def pending(_):
            entered.set()
            release.wait(1)
            return "old command"

        s.transcribe = pending
        s.utterances.put((s.session, None))
        s.utterances.put((s.session, None))
        thread = threading.Thread(target=s.recognize, daemon=True)
        thread.start()
        self.assertTrue(entered.wait(1))
        s.submit({"action": "stop"})
        self.assertTrue(s.utterances.empty())
        s.submit({"action": "listen", "value": True})
        s.enabled.set()
        s.closed.set()
        release.set()
        thread.join(1)
        self.assertFalse(any(args[0] == "transcript" for args, _ in self.events.call_args_list))

    def test_cancel_playback_preserves_mic_and_discards_old_reply(self):
        s = self.speech
        s.enabled.set()
        generation = s.generation
        s.submit({"action": "cancel"})
        s.speak("stale response", generation)
        self.assertTrue(s.enabled.is_set())
        self.assertIsNone(s.tts)


if __name__ == "__main__":
    unittest.main()
