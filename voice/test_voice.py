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
